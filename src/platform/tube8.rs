//! Tube8. yt-dlp has no working support for it, and its guesswork "finds" the
//! site's icons. The page itself names an address that lists all versions of
//! the video.

use serde::Deserialize;

use super::instagram::meta;
use super::web::WebClient;
use super::{ErrorKind, FetchError, Fetched, Request, ytdlp};

const MARKER: &str = "\"mediaDefinitions\":";

pub async fn fetch(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    let page = request.web.get(&request.url).text().await.map_err(|error| error.during("video page"))?;
    let address = find_video(&request.web, &request.url, &page).await?;
    let extra = ["--referer".to_owned(), request.url.clone()];
    let title = meta(&page, "og:title");
    let mut files = ytdlp::fetch(request, &address, &extra).await?;
    for file in &mut files {
        file.title.clone_from(&title);
    }
    Ok(files)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    format: Option<String>,
    #[serde(default)]
    video_url: String,
    quality: Option<serde_json::Value>,
}

impl Version {
    /// "1080" or 1080; lists of qualities mean there is no single one.
    fn height(&self) -> u32 {
        match &self.quality {
            Some(serde_json::Value::String(text)) => text.parse().unwrap_or(0),
            Some(serde_json::Value::Number(number)) => {
                number.as_u64().and_then(|height| height.try_into().ok()).unwrap_or(0)
            }
            _ => 0,
        }
    }
}

async fn find_video(web: &WebClient, page_url: &str, page: &str) -> Result<String, FetchError> {
    let missing = || FetchError::new(ErrorKind::Unsupported, "no video on the page");
    let versions = parse_page(page).ok_or_else(missing)?;
    let list = versions
        .iter()
        .find(|version| version.format.as_deref() == Some("mp4") && !version.video_url.is_empty())
        .ok_or_else(missing)?;
    let answer = web
        .get(&list.video_url)
        .header("referer", page_url)
        .text()
        .await
        .map_err(|error| error.during("list of versions"))?;
    best(&answer).ok_or_else(|| FetchError::new(ErrorKind::Unsupported, "the list of versions can't be read"))
}

fn parse_page(page: &str) -> Option<Vec<Version>> {
    let start = page.find(MARKER)? + MARKER.len();
    // The rest of the page follows directly after the list.
    serde_json::Deserializer::from_str(&page[start..]).into_iter::<Vec<Version>>().next()?.ok()
}

fn best(answer: &str) -> Option<String> {
    let versions: Vec<Version> = serde_json::from_str(answer).ok()?;
    versions
        .into_iter()
        .filter(|version| version.video_url.starts_with("https://"))
        .max_by_key(Version::height)
        .map(|version| version.video_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_list_in_the_page() {
        let page = r#"<script>var x = {"stime":1,"mediaDefinitions":[{"format":"hls","videoUrl":"https:\/\/t\/hls\/?s=1","remote":true,"segmentFormats":{"video":"fmp4"}},{"format":"mp4","videoUrl":"https:\/\/t\/mp4\/?s=2","remote":true}],"more":1};</script>"#;
        let versions = parse_page(page).unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[1].video_url, "https://t/mp4/?s=2");
        assert!(parse_page("<html></html>").is_none());
    }

    #[test]
    fn takes_the_best_version() {
        let answer = r#"[{"format":"mp4","quality":"720","videoUrl":"https://v/720.mp4"},
            {"format":"mp4","quality":1080,"videoUrl":"https://v/1080.mp4"},
            {"format":"mp4","quality":["1080","720"],"videoUrl":"https://v/master.m3u8"},
            {"format":"mp4","quality":"2160","videoUrl":""}]"#;
        assert_eq!(best(answer).as_deref(), Some("https://v/1080.mp4"));
        assert_eq!(best("<html>"), None);
    }
}
