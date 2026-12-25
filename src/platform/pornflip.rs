//! PornFlip. yt-dlp's own support looks for an address the site no longer has;
//! the page still names a playlist that yt-dlp can download as it is.

use std::sync::LazyLock;

use regex::Regex;
use tracing::debug;

use super::instagram::{meta, unescape_html};
use super::{ErrorKind, FetchError, Fetched, Request, ytdlp};

pub async fn fetch(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    let page = request.web.get(&request.url).text().await.map_err(|error| error.during("video page"));
    let found = page.and_then(|page| {
        let stream =
            parse_page(&page).ok_or_else(|| FetchError::new(ErrorKind::Unsupported, "no video on the page"))?;
        Ok((stream, meta(&page, "og:title")))
    });
    match found {
        Ok((stream, title)) => {
            let mut files = ytdlp::fetch(request, &stream, &[]).await?;
            for file in &mut files {
                file.title.clone_from(&title);
            }
            Ok(files)
        }
        // The site changes back and forth; at times yt-dlp's own support works.
        Err(error) => {
            debug!(%error, "couldn't use the page, leaving it to yt-dlp");
            ytdlp::fetch(request, &request.url, &[]).await
        }
    }
}

fn parse_page(page: &str) -> Option<String> {
    static SOURCE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r#"<source src="([^"]+)"[^>]*type="application/x-mpegURL""#).ok());
    let found = SOURCE.as_ref()?.captures(page)?;
    Some(unescape_html(&found[1]))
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
