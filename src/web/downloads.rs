//! The public side: direct download links.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use bytes::Bytes;
use futures_util::Stream;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;
use tracing::{error, warn};

use super::assets;
use crate::app::App;
use crate::links::encode_name;
use crate::media::mime_type;
use crate::store::{Db, LinkRow};
use crate::util::{human_minutes, now};

const CHUNK: usize = 256 * 1024;

/// Links work without the file name too; this just adds it.
pub async fn without_name(State(app): State<Arc<App>>, Path(token): Path<String>) -> Response {
    match app.db.link(token).await {
        Ok(Some(link)) => Redirect::temporary(&app.links.address_of(&link)).into_response(),
        Ok(None) => unknown(&app),
        Err(error) => broken(&app, &error),
    }
}

pub async fn download(
    State(app): State<Arc<App>>,
    Path((token, _)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let link = match app.db.link(token).await {
        Ok(Some(link)) => link,
        Ok(None) => return unknown(&app),
        Err(error) => return broken(&app, &error),
    };
    if !link.works(now()) {
        return gone(&app, &link);
    }
    // Sharing the lock keeps the file from being deleted while it's opened.
    // After that it can be read to the end even if it is deleted.
    let lock = app.cache.lock(&link.file_key);
    let _shared = lock.read().await;
    let path = app.cache.dir(&link.file_key).join(&link.file);
    let mut file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(error) => {
            warn!(%error, "a linked file is missing");
            return gone(&app, &link);
        }
    };
    let size = match file.metadata().await {
        Ok(info) if info.is_file() => info.len(),
        _ => return gone(&app, &link),
    };

    let tag = format!("\"{}-{size:x}\"", link.file_key.get(..16).unwrap_or_default());
    let modified = httpdate::fmt_http_date(UNIX_EPOCH + Duration::from_secs(link.created_at.unsigned_abs()));
    let text = |name: header::HeaderName| headers.get(name).and_then(|value| value.to_str().ok());

    // A changed file would have a different tag; then the whole file is due.
    let range =
        text(header::RANGE).filter(|_| text(header::IF_RANGE).is_none_or(|known| known == tag || known == modified));
    let (status, start, length) = match parse_range(range, size) {
        Span::Whole => (StatusCode::OK, 0, size),
        Span::Part { start, end } => (StatusCode::PARTIAL_CONTENT, start, end - start + 1),
        Span::Outside => {
            let headers = [(header::CONTENT_RANGE, format!("bytes */{size}"))];
            return (StatusCode::RANGE_NOT_SATISFIABLE, headers).into_response();
        }
    };

    let mut response = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime_type(&link.name))
        .header(header::CONTENT_LENGTH, length)
        .header(header::CONTENT_DISPOSITION, disposition(&link.name))
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ETAG, tag)
        .header(header::LAST_MODIFIED, modified)
        .header(header::CACHE_CONTROL, "private, no-transform");
    if status == StatusCode::PARTIAL_CONTENT {
        response = response.header(header::CONTENT_RANGE, format!("bytes {start}-{}/{size}", start + length - 1));
    }

    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        if start > 0
            && let Err(error) = file.seek(std::io::SeekFrom::Start(start)).await
        {
            return broken(&app, &error);
        }
        Body::from_stream(Counted {
            inner: ReaderStream::with_capacity(file.take(length), CHUNK),
            sent: 0,
            started: start == 0,
            link: link.id,
            db: app.db.clone(),
        })
    };
    response.body(body).unwrap_or_else(|error| broken(&app, &error))
}

/// Adds up what was really sent and records it when the transfer ends.
struct Counted<S> {
    inner: S,
    sent: u64,
    started: bool,
    link: i64,
    db: Db,
}

impl<S: Stream<Item = std::io::Result<Bytes>> + Unpin> Stream for Counted<S> {
    type Item = std::io::Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let next = Pin::new(&mut self.inner).poll_next(context);
        if let Poll::Ready(Some(Ok(chunk))) = &next {
            self.sent += chunk.len() as u64;
        }
        next
    }
}

impl<S> Drop for Counted<S> {
    fn drop(&mut self) {
        let (db, link, started, sent) = (self.db.clone(), self.link, self.started, self.sent);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                if let Err(error) = db.count_transfer(link, started, sent, now()).await {
                    warn!(%error, "can't count a download");
                }
            });
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Span {
    Whole,
    /// Both ends included.
    Part {
        start: u64,
        end: u64,
    },
    Outside,
}

/// Understands one range. Anything unusual, like several ranges at once, gets
/// the whole file, which is always a valid answer.
fn parse_range(header: Option<&str>, size: u64) -> Span {
    let Some((first, last)) = header
        .and_then(|header| header.trim().strip_prefix("bytes="))
        .filter(|ranges| !ranges.contains(','))
        .and_then(|range| range.trim().split_once('-'))
    else {
        return Span::Whole;
    };
    let (start, end) = match (first.trim().parse::<u64>(), last.trim()) {
        (Ok(start), "") => (start, size.saturating_sub(1)),
        (Ok(start), last) => match last.parse::<u64>() {
            Ok(end) if end >= start => (start, end.min(size.saturating_sub(1))),
            _ => return Span::Whole,
        },
        // "-500" means the last 500 bytes.
        (Err(_), last) if first.trim().is_empty() => match last.parse::<u64>() {
            Ok(0) => return Span::Outside,
            Ok(count) => (size.saturating_sub(count), size.saturating_sub(1)),
            Err(_) => return Span::Whole,
        },
        _ => return Span::Whole,
    };
    if start >= size { Span::Outside } else { Span::Part { start, end } }
}

/// Makes browsers save the file under its readable name.
fn disposition(name: &str) -> HeaderValue {
    let plain: String = name
        .chars()
        .map(
            |letter| if letter.is_ascii_graphic() && !"\"\\%".contains(letter) || letter == ' ' { letter } else { '_' },
        )
        .collect();
    HeaderValue::from_str(&format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{}", encode_name(name)))
        .unwrap_or(HeaderValue::from_static("attachment"))
}

fn unknown(app: &App) -> Response {
    notice(app, StatusCode::NOT_FOUND, "Link not found", "This link doesn't exist. Check that you copied all of it.")
}

fn gone(app: &App, link: &LinkRow) -> Response {
    let minutes = u32::try_from((link.expires_at - link.created_at) / 60).unwrap_or(0);
    let (title, message) = if link.revoked_at.is_some() {
        (
            "This link was switched off",
            "It no longer works. Send the original link to the bot again to get a new one.".to_owned(),
        )
    } else if now() < link.expires_at {
        (
            "This file is gone",
            "It was removed early to make room. Send the original link to the bot again to get a new one.".to_owned(),
        )
    } else {
        (
            "This link has expired",
            format!(
                "Direct links work for {}. Send the original link to the bot again to get a new one.",
                human_minutes(minutes.max(1))
            ),
        )
    };
    notice(app, StatusCode::GONE, title, &message)
}

fn broken(app: &App, problem: &dyn std::fmt::Display) -> Response {
    error!(%problem, "a download failed");
    notice(app, StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong", "Please try again in a moment.")
}

fn notice(app: &App, status: StatusCode, title: &str, message: &str) -> Response {
    let page = assets::notice_page(title, message, app.telegram.status().username.as_deref());
    let headers = [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")];
    (status, headers, page).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        let part = |start, end| Span::Part { start, end };
        for (header, expected) in [
            (None, Span::Whole),
            (Some("bytes=0-"), part(0, 99)),
            (Some("bytes=10-19"), part(10, 19)),
            (Some("bytes=90-500"), part(90, 99)),
            (Some("bytes=-10"), part(90, 99)),
            (Some("bytes=-500"), part(0, 99)),
            (Some("bytes=100-"), Span::Outside),
            (Some("bytes=-0"), Span::Outside),
            (Some("bytes=20-10"), Span::Whole),
            (Some("bytes=0-1,5-6"), Span::Whole),
            (Some("items=0-1"), Span::Whole),
            (Some("bytes=a-b"), Span::Whole),
        ] {
            assert_eq!(parse_range(header, 100), expected, "{header:?}");
        }
    }

    #[test]
    fn file_names_in_headers() {
        let text = |name: &str| disposition(name).to_str().unwrap().to_owned();
        assert_eq!(text("A clip.mp4"), "attachment; filename=\"A clip.mp4\"; filename*=UTF-8''A%20clip.mp4");
        assert_eq!(text("سلام \"x\".mp4").split(';').nth(1), Some(" filename=\"____ _x_.mp4\""));
        assert!(!text("a\r\nSet-Cookie: x").contains('\n'));
    }
}
