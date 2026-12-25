//! Spotify songs. Spotify's own audio is copy-protected, so this looks up which
//! song a link means and downloads the best match from YouTube.

use url::Url;

use super::instagram::meta;
use super::web::WebClient;
use super::{ErrorKind, FetchError, Fetched, Request, ytdlp};

pub async fn fetch(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    let song = look_up(&request.web, &request.url).await.map_err(|error| error.during("Spotify"))?;
    // "ytsearch1:" means: search YouTube and take the first result.
    let search = format!("ytsearch1:{}", song.search_text());
    let extra = ["-x", "--audio-format", "mp3"].map(str::to_owned);
    let mut files = ytdlp::fetch(request, &search, &extra).await?;
    for file in &mut files {
        file.title = Some(song.title.clone());
        if song.artist.is_some() {
            file.performer.clone_from(&song.artist);
        }
    }
    Ok(files)
}

#[derive(Debug, PartialEq, Eq)]
struct Song {
    title: String,
    artist: Option<String>,
}

impl Song {
    fn search_text(&self) -> String {
        match &self.artist {
            Some(artist) => format!("{artist} {}", self.title),
            None => self.title.clone(),
        }
    }
}

async fn look_up(web: &WebClient, raw_url: &str) -> Result<Song, FetchError> {
    let page = web.get(raw_url).text().await;
    if let Some(song) = page.as_deref().ok().and_then(parse_page) {
        return Ok(song);
    }
    // The page changes now and then. This one is made for other programs, but
    // it doesn't name the artist.
    let mut address =
        Url::parse("https://open.spotify.com/oembed").map_err(|error| FetchError::from_text(error.to_string()))?;
    address.query_pairs_mut().append_pair("url", raw_url);
    let answer = web.get(address.as_str()).text().await?;
    serde_json::from_str::<serde_json::Value>(&answer)
        .ok()
        .and_then(|answer| answer.get("title")?.as_str().map(|title| title.trim().to_owned()))
        .filter(|title| !title.is_empty())
        .map(|title| Song { title, artist: None })
        .ok_or_else(|| FetchError::new(ErrorKind::NotFound, "no song title found"))
}

fn parse_page(page: &str) -> Option<Song> {
    Some(Song {
        title: meta(page, "og:title")?,
        artist: meta(page, "music:musician_description")
            // "Rick Astley · Whenever You Need Somebody · Song · 1987"
            .or_else(|| meta(page, "og:description")?.split(" · ").next().map(str::to_owned))
            .filter(|artist| !artist.trim().is_empty()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_title_and_artist() {
        let page = r#"<meta property="og:title" content="Never Gonna Give You Up"/><meta property="og:description" content="Rick Astley · Whenever You Need Somebody · Song · 1987"/>"#;
        let song = parse_page(page).unwrap();
        assert_eq!(song.search_text(), "Rick Astley Never Gonna Give You Up");
        let page = r#"<meta property="og:title" content="A &amp; B"/><meta name="music:musician_description" content="C, D"/>"#;
        assert_eq!(parse_page(page), Some(Song { title: "A & B".into(), artist: Some("C, D".into()) }));
        assert_eq!(parse_page("<html></html>"), None);
        assert_eq!(Song { title: "T".into(), artist: None }.search_text(), "T");
    }
}
