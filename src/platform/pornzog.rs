//! PornZog only shows the players of other sites. yt-dlp knows several of them,
//! some under another address than the one in the page.

use std::sync::LazyLock;

use regex::Regex;
use url::Url;

use super::instagram::{meta, unescape_html};
use super::{FetchError, Fetched, Request, ytdlp};

pub async fn fetch(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    let page = request.web.get(&request.url).text().await.map_err(|error| error.during("video page"))?;
    let title = meta(&page, "og:title");
    // Without a known player, yt-dlp may still find something by itself.
    let address = find_player(&page).unwrap_or_else(|| request.url.clone());
    let mut files = ytdlp::fetch(request, &address, &[]).await?;
    if title.is_some() {
        for file in &mut files {
            file.title.clone_from(&title);
        }
    }
    Ok(files)
}

fn find_player(page: &str) -> Option<String> {
    static FRAME: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"<iframe[^>]+src="([^"]+)""#).ok());
    FRAME
        .as_ref()?
        .captures_iter(page)
        .filter_map(|frame| Url::parse(&unescape_html(&frame[1])).ok())
        .filter(|player| player.host_str().is_some_and(|host| !host.ends_with("pornzog.com")))
        .find(|player| player.path().contains("embed"))
        .map(known_address)
}

/// The Txxx sites serve their players from "video" + their own name, e.g.
/// videotxxx.com for txxx.com, and yt-dlp only knows the latter.
fn known_address(mut player: Url) -> String {
    const FAMILY: &[&str] =
        &["txxx.com", "voyeurhit.com", "upornia.com", "hclips.com", "hotmovs.com", "hdzog.com", "vjav.com"];
    let host = player.host_str().unwrap_or_default().to_owned();
    if let Some(name) = host.strip_prefix("video")
        && FAMILY.contains(&name)
        && player.set_host(Some(name)).is_ok()
    {
        player.set_query(None);
    }
    player.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_player_of_the_other_site() {
        let page = r#"<iframe src="https://ads.example.com/banner"></iframe>
            <iframe width="1" src="https://pornzog.com/embed.php?id=1"></iframe>
            <iframe src="https://videotxxx.com/embed/21694749/?promo=23760&amp;source="></iframe>"#;
        assert_eq!(find_player(page).as_deref(), Some("https://txxx.com/embed/21694749/"));
        let page = r#"<iframe src="https://tubepornclassic.com/embed/12/?promo=1"></iframe>"#;
        assert_eq!(find_player(page).as_deref(), Some("https://tubepornclassic.com/embed/12/?promo=1"));
        assert_eq!(find_player("<html></html>"), None);
    }
}
