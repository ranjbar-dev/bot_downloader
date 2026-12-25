//! PornFlip. yt-dlp's own support looks for an address the site no longer has;
//! the page still names a playlist that yt-dlp can download as it is.

use std::sync::LazyLock;

use regex::Regex;
use tracing::debug;

use super::html::{meta, unescape};
use super::{ErrorKind, FetchError, Fetched, Request, ytdlp};
use crate::util::pattern;

pub async fn fetch(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    let page = request.web.get(&request.url).text().await.map_err(|error| error.during("video page"));
    let found = page.and_then(|page| {
        let stream =
            parse_page(&page).ok_or_else(|| FetchError::new(ErrorKind::Unsupported, "no video on the page"))?;
        Ok((stream, meta(&page, "og:title")))
    });
    match found {
        Ok((stream, title)) => ytdlp::fetch_titled(request, &stream, &[], title).await,
        // The site changes back and forth; at times yt-dlp's own support works.
        Err(error) => {
            debug!(%error, "couldn't use the page, leaving it to yt-dlp");
            ytdlp::fetch(request, &request.url, &[]).await
        }
    }
}

fn parse_page(page: &str) -> Option<String> {
    static SOURCE: LazyLock<Regex> =
        LazyLock::new(|| pattern(r#"<source src="([^"]+)"[^>]*type="application/x-mpegURL""#));
    SOURCE.captures(page).map(|source| unescape(&source[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_playlist() {
        let page =
            r#"<video><source src="https://e.com/master.m3u8?a=1&amp;b=2" type="application/x-mpegURL"></video>"#;
        assert_eq!(parse_page(page).as_deref(), Some("https://e.com/master.m3u8?a=1&b=2"));
        assert_eq!(parse_page(r#"<source src="https://e.com/a.mp4" type="video/mp4">"#), None);
    }
}
