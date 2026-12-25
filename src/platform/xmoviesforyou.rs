//! XMoviesForYou. The page is only a list of links to file hosts that yt-dlp
//! doesn't know. Its "Stream Online" player asks the site for a playlist, which
//! yt-dlp can download. Older posts have no player; for those the MixDrop copy
//! is used, the only one of the hosts that usually still works.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::Deserialize;
use url::Url;

use super::instagram::meta;
use super::web::WebClient;
use super::{ErrorKind, FetchError, Fetched, Request, ytdlp};

/// MixDrop ties a file address to the browser name that asked for it, so the
/// page and the download must use the same one.
const MIXDROP_BROWSER: &str = "Mozilla/5.0";

pub async fn fetch(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    let page = request.web.get(&request.url).text().await.map_err(|error| error.during("video page"))?;
    // No fallback to the page itself: yt-dlp would download an unrelated clip.
    let (address, extra) = match parse_page(&page) {
        Some((id, target)) => player(&request.web, &request.url, &id, &target).await?,
        None => match parse_mixdrop_link(&page) {
            Some((host, id)) => mixdrop(&request.web, &host, &id).await?,
            None => return Err(FetchError::new(ErrorKind::Unsupported, "no player and no MixDrop copy on the page")),
        },
    };
    let title = meta(&page, "og:title");
    let mut files = ytdlp::fetch(request, &address, &extra).await?;
    for file in &mut files {
        file.title.clone_from(&title);
    }
    Ok(files)
}

/// Asks the site for the playlist, like its own player does.
async fn player(web: &WebClient, page: &str, id: &str, target: &str) -> Result<(String, Vec<String>), FetchError> {
    #[derive(Deserialize)]
    struct Answer {
        #[serde(default)]
        url: String,
        #[serde(default)]
        error: String,
    }
    let mut address = Url::parse(page)
        .and_then(|page| page.join(&format!("/api/stream/{id}")))
        .map_err(|error| FetchError::from_text(error.to_string()))?;
    address.query_pairs_mut().clear().append_pair("target", target);
    let answer =
        web.get(address.as_str()).header("referer", page).text().await.map_err(|error| error.during("player"))?;
    let answer: Answer = serde_json::from_str(&answer)
        .map_err(|_| FetchError::new(ErrorKind::Unsupported, "player: unexpected answer"))?;
    if answer.url.is_empty() {
        return Err(FetchError::new(ErrorKind::NotFound, format!("player: no video ({})", answer.error)));
    }
    // The video server only answers requests that seem to come from the site.
    let extra = ["--add-header", "Origin:https://xmoviesforyou.com", "--referer", "https://xmoviesforyou.com/"];
    Ok((answer.url, extra.map(str::to_owned).to_vec()))
}

async fn mixdrop(web: &WebClient, host: &str, id: &str) -> Result<(String, Vec<String>), FetchError> {
    let origin = format!("https://{host}/");
    let page = web
        .get(&format!("{origin}e/{id}"))
        .header("user-agent", MIXDROP_BROWSER)
        .header("referer", origin.clone())
        .text()
        .await
        .map_err(|error| error.during("MixDrop"))?;
    let address = parse_mixdrop_page(&page)
        .ok_or_else(|| FetchError::new(ErrorKind::NotFound, "MixDrop: no video, probably removed"))?;
    let extra = ["--referer", &origin, "--user-agent", MIXDROP_BROWSER];
    Ok((address, extra.map(str::to_owned).to_vec()))
}

fn regex(cell: &'static LazyLock<Option<Regex>>) -> Option<&'static Regex> {
    cell.as_ref()
}

fn parse_page(page: &str) -> Option<(String, String)> {
    static ID: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"const videoId = "(\d+)""#).ok());
    static TARGET: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"const target = "([\w-]+)""#).ok());
    let id = regex(&ID)?.captures(page)?;
    let target = regex(&TARGET)?.captures(page)?;
    Some((id[1].to_owned(), target[1].to_owned()))
}

/// MixDrop changes its address often: mixdrop.ag, mxdrop.click, mixdrp.to...
fn parse_mixdrop_link(page: &str) -> Option<(String, String)> {
    static LINK: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"https?://([\w.-]*mi?xdro?p[\w.-]*)/[fe]/(\w+)").ok());
    let link = regex(&LINK)?.captures(page)?;
    Some((link[1].to_owned(), link[2].to_owned()))
}

fn parse_mixdrop_page(page: &str) -> Option<String> {
    static ADDRESS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"MDCore\.wurl="([^"]+)""#).ok());
    let script = unpack(page);
    let address = regex(&ADDRESS)?.captures(&script)?[1].to_owned();
    Some(if address.starts_with("//") { format!("https:{address}") } else { address })
}

/// Undoes the common "p,a,c,k,e,r" script packing: every word in the packed
/// text is a number that stands for an entry in a word list.
fn unpack(page: &str) -> String {
    static PACKED: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"\}\('(.*?)',(\d+),\d+,'(.*?)'\.split\('\|'\)").ok());
    static WORD: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\b\w+\b").ok());
    const DIGITS: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

    let (Some(packed), Some(word)) = (regex(&PACKED).and_then(|packed| packed.captures(page)), regex(&WORD)) else {
        return page.to_owned();
    };
    let base: usize = packed[2].parse().unwrap_or(0);
    let words: Vec<_> = packed[3].split('|').collect();
    word.replace_all(&packed[1], |found: &Captures<'_>| {
        let number = found[0].chars().try_fold(0_usize, |number, letter| {
            let digit = DIGITS.find(letter).filter(|digit| *digit < base)?;
            number.checked_mul(base)?.checked_add(digit)
        });
        match number.and_then(|number| words.get(number)) {
            Some(replacement) if !replacement.is_empty() => (*replacement).to_owned(),
            _ => found[0].to_owned(),
        }
    })
    .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_player() {
        let page = "const videoId = \"179276423240195\";\n                    const target = \"dedi_1\";";
        assert_eq!(parse_page(page), Some(("179276423240195".into(), "dedi_1".into())));
        assert_eq!(parse_page("<html></html>"), None);
        assert_eq!(parse_page("const videoId = \"1\";"), None);
    }

    #[test]
    fn finds_the_mixdrop_copy() {
        let page = r#"<a href="https://mixdrop.ag/f/el0eqv8vbvjn8k" target="_blank">"#;
        assert_eq!(parse_mixdrop_link(page), Some(("mixdrop.ag".into(), "el0eqv8vbvjn8k".into())));
        assert_eq!(parse_mixdrop_link("https://streamtape.com/v/abc"), None);
        let page = r#"eval(function(p,a,c,k,e,d){...}('1.13="//3-2.7.6/12/5.4?11=10";1.9="8";',10,14,'|MDCore|delivery42|a|mp4|el0eqv8vbvjn8k|net|mxcontent|x|y|tok|s|v2|wurl'.split('|'),0,{}))"#;
        assert_eq!(
            parse_mixdrop_page(page).as_deref(),
            Some("https://a-delivery42.mxcontent.net/v2/el0eqv8vbvjn8k.mp4?s=tok")
        );
        assert_eq!(parse_mixdrop_page("<html>file was deleted</html>"), None);
    }
}
