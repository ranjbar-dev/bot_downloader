//! The dashboard's files, built into the program.

use std::sync::{Arc, LazyLock};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::app::App;
use crate::util::sha256_hex;

struct Asset {
    path: &'static str,
    kind: &'static str,
    data: &'static [u8],
}

macro_rules! asset {
    ($path:literal, $kind:literal) => {
        Asset { path: $path, kind: $kind, data: include_bytes!(concat!("../../web/", $path)) }
    };
}

const INDEX: Asset = asset!("index.html", "text/html; charset=utf-8");
const ASSETS: &[Asset] = &[
    asset!("app.js", "text/javascript; charset=utf-8"),
    asset!("common.js", "text/javascript; charset=utf-8"),
    asset!("pages/overview.js", "text/javascript; charset=utf-8"),
    asset!("pages/queue.js", "text/javascript; charset=utf-8"),
    asset!("pages/downloads.js", "text/javascript; charset=utf-8"),
    asset!("pages/files.js", "text/javascript; charset=utf-8"),
    asset!("pages/users.js", "text/javascript; charset=utf-8"),
    asset!("pages/broadcast.js", "text/javascript; charset=utf-8"),
    asset!("pages/settings.js", "text/javascript; charset=utf-8"),
    asset!("pages/logs.js", "text/javascript; charset=utf-8"),
    asset!("kit.js", "text/javascript; charset=utf-8"),
    asset!("kit-theme.js", "text/javascript; charset=utf-8"),
    asset!("vendor/preact-htm.js", "text/javascript; charset=utf-8"),
    asset!("kit.css", "text/css; charset=utf-8"),
    asset!("icon.svg", "image/svg+xml"),
];
const NOTICE: &str = include_str!("../../web/notice.html");

pub async fn index(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    send(&app, &INDEX, &headers).await
}

pub async fn asset(State(app): State<Arc<App>>, Path(path): Path<String>, headers: HeaderMap) -> Response {
    match ASSETS.iter().find(|asset| asset.path == path) {
        Some(asset) => send(&app, asset, &headers).await,
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

pub async fn icon(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    asset(State(app), Path("icon.svg".to_owned()), headers).await
}

async fn send(app: &App, asset: &Asset, headers: &HeaderMap) -> Response {
    // For working on the dashboard without rebuilding the program.
    if let Some(dir) = &app.config.web_dir
        && let Ok(data) = tokio::fs::read(dir.join(asset.path)).await
    {
        return ([(header::CONTENT_TYPE, asset.kind), (header::CACHE_CONTROL, "no-store")], data).into_response();
    }
    static TAGS: LazyLock<Vec<(&str, String)>> = LazyLock::new(|| {
        ASSETS
            .iter()
            .chain([&INDEX])
            .map(|asset| (asset.path, format!("\"{}\"", &sha256_hex(asset.data)[..20])))
            .collect()
    });
    let tag = TAGS.iter().find(|(path, _)| *path == asset.path).map_or("", |(_, tag)| tag.as_str());
    // Browsers check for a new version each time, but only load it if there is one.
    let cached = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|known| known.contains(tag));
    let common = [(header::ETAG, tag), (header::CACHE_CONTROL, "no-cache")];
    if cached {
        return (StatusCode::NOT_MODIFIED, common).into_response();
    }
    (common, [(header::CONTENT_TYPE, asset.kind)], asset.data).into_response()
}

/// A small page for links that don't work.
pub fn notice_page(title: &str, message: &str, bot: Option<&str>) -> String {
    let button = bot.map_or_else(String::new, |name| {
        format!(r#"<a class="btn is-primary is-wide" href="https://t.me/{}">Open the bot</a>"#, escape(name))
    });
    NOTICE.replace("{title}", &escape(title)).replace("{message}", &escape(message)).replace("{button}", &button)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_pages_are_complete_and_safe() {
        let page = notice_page("A <b> title", "It's gone", Some("my_bot"));
        assert!(page.contains("A &lt;b&gt; title") && page.contains("https://t.me/my_bot"));
        assert!(!page.contains("{title}") && !page.contains("{button}"));
        assert!(!notice_page("a", "b", None).contains("t.me"));
    }
}
