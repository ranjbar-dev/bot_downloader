//! xHamster. yt-dlp reads a part of the page that the site leaves empty at
//! times. Then the signed file addresses are elsewhere in the same page. They
//! only work from the address that loaded the page and for a few hours, so they
//! are looked up right before the download.

use std::collections::HashMap;

use serde::Deserialize;
use tracing::debug;

use super::{ErrorKind, FetchError, Fetched, Request, ytdlp};

const MARKER: &str = "window.initials=";

pub async fn fetch(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    let page = request.web.get(&request.url).text().await.map_err(|error| error.during("video page"));
    match page.and_then(|page| parse_page(&page)) {
        Ok(video) => {
            let mut files = ytdlp::fetch(request, &video.address, &[]).await?;
            for file in &mut files {
                file.title.clone_from(&video.title);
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

#[derive(Debug, PartialEq, Eq)]
struct Video {
    address: String,
    title: Option<String>,
}

/// Finds the best version in the data the page carries along.
fn parse_page(page: &str) -> Result<Video, FetchError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Initials {
        download_dropdown_component: Option<Dropdown>,
        video_model: Option<Model>,
    }
    #[derive(Deserialize)]
    struct Dropdown {
        sources: Option<Sources>,
    }
    #[derive(Deserialize)]
    struct Sources {
        #[serde(default)]
        mp4: HashMap<String, String>,
    }
    #[derive(Deserialize)]
    struct Model {
        title: Option<String>,
    }

    let broken = |reason: &str| FetchError::new(ErrorKind::Unsupported, reason);
    let start = page.find(MARKER).ok_or_else(|| broken("no video data on the page"))? + MARKER.len();
    // The rest of the page follows directly after the data.
    let initials = serde_json::Deserializer::from_str(&page[start..])
        .into_iter::<Initials>()
        .next()
        .and_then(Result::ok)
        .ok_or_else(|| broken("the video data can't be read"))?;
    let address = initials
        .download_dropdown_component
        .and_then(|dropdown| dropdown.sources)
        .into_iter()
        .flat_map(|sources| sources.mp4)
        .filter(|(_, address)| !address.is_empty())
        .filter_map(|(label, address)| Some((label.trim_end_matches('p').parse::<u32>().ok()?, address)))
        .max()
        .map(|(_, address)| address)
        .ok_or_else(|| broken("no downloadable version on the page"))?;
    Ok(Video { address, title: initials.video_model.and_then(|model| model.title) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = concat!(
        r#"<html><body><script id='initials-script'>window.initials={"videoModel":{"id":28671844,"title":"A title"},"#,
        r#""downloadDropdownComponent":{"videoId":28671844,"sources":{"#,
        r#""mp4":{"144p":"https://video7.xhcdn.com/key=aaa,end=1,limit=3/144p.h264.mp4","#,
        r#""1080p":"https://video7.xhcdn.com/key=bbb,end=1,limit=3/1080p.h264.mp4","#,
        r#""720p":"https://video7.xhcdn.com/key=ccc,end=1,limit=3/720p.h264.mp4"},"#,
        r#""download":{"144p":{"size":30513561.6}}}}};</script><div>rest of page</div></body></html>"#
    );

    #[test]
    fn takes_the_best_version() {
        let video = parse_page(PAGE).unwrap();
        assert_eq!(video.address, "https://video7.xhcdn.com/key=bbb,end=1,limit=3/1080p.h264.mp4");
        assert_eq!(video.title.as_deref(), Some("A title"));
    }

    #[test]
    fn complains_about_other_pages() {
        for page in [
            "<html>no initials here</html>",
            r#"window.initials={"downloadDropdownComponent":{"sources":{"mp4":{}}}}"#,
            r#"window.initials={"downloadDropdownComponent":null}"#,
            "window.initials={broken",
        ] {
            assert!(parse_page(page).is_err(), "{page}");
        }
    }
}
