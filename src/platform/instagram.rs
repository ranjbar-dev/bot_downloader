//! Instagram: posts and reels through yt-dlp, profile links as a small card
//! with the profile picture and the numbers next to it.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use url::Url;

use super::web::WebClient;
use super::{ErrorKind, FetchError, Fetched, Request, ytdlp};
use crate::util::human_count;

/// First parts of an address that are sections of the site, not people.
const SECTIONS: &[&str] = &[
    "p",
    "reel",
    "reels",
    "tv",
    "stories",
    "explore",
    "accounts",
    "direct",
    "about",
    "developer",
    "legal",
    "privacy",
    "terms",
];

/// The id Instagram's own website sends with its requests.
const WEB_APP_ID: &str = "936619743392459";

const PICTURE_LIMIT: u64 = 32 << 20;

pub fn is_profile(raw_url: &str) -> bool {
    username(raw_url).is_some()
}

fn username(raw_url: &str) -> Option<String> {
    let url = Url::parse(raw_url).ok()?;
    let mut parts = url.path_segments()?.filter(|part| !part.is_empty());
    let first = parts.next()?;
    (parts.next().is_none() && !SECTIONS.contains(&first.to_ascii_lowercase().as_str())).then(|| first.to_owned())
}

pub async fn post(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    match ytdlp::fetch(request, &request.url, &[]).await {
        // Only here does this error mean "it's a picture". On a video site it
        // means that yt-dlp couldn't read the page, and a preview picture in
        // place of the video would be wrong.
        Err(error)
            if error.detail.contains("No video formats found") || error.detail.contains("no video in this post") =>
        {
            ytdlp::fetch_pictures(request).await
        }
        other => other,
    }
}

pub async fn profile(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    let cookies = match &request.cookies {
        Some(path) => cookie_header(&tokio::fs::read_to_string(path).await.unwrap_or_default(), "instagram.com"),
        None => String::new(),
    };
    let card = match from_page(&request.web, &request.url, &cookies).await {
        Ok(card) => card,
        Err(first) => match username(&request.url) {
            Some(name) => from_api(&request.web, &name, &cookies).await.map_err(|_| first)?,
            None => return Err(first),
        },
    };
    let picture = request.dir.join("avatar.jpg");
    request
        .web
        .get(&card.picture)
        .save(&picture, PICTURE_LIMIT)
        .await
        .map_err(|error| error.during("profile picture"))?;
    Ok(vec![Fetched { title: Some(card.title), caption: Some(card.caption), ..Fetched::at(picture) }])
}

#[derive(Debug, PartialEq, Eq)]
struct Card {
    picture: String,
    title: String,
    caption: String,
}

/// The public page describes the profile for link previews.
async fn from_page(web: &WebClient, url: &str, cookies: &str) -> Result<Card, FetchError> {
    let mut page = web.get(url);
    if !cookies.is_empty() {
        page = page.header("cookie", cookies);
    }
    let page = page.text().await.map_err(|error| error.during("profile page"))?;
    let picture = meta(&page, "og:image").ok_or_else(|| {
        FetchError::new(ErrorKind::LoginNeeded, "Instagram doesn't show this profile without a login")
    })?;
    let description = meta(&page, "og:description").unwrap_or_default();
    Ok(Card {
        picture,
        title: meta(&page, "og:title").unwrap_or_else(|| "Instagram profile".to_owned()),
        caption: caption(&description),
    })
}

/// What Instagram's website itself asks for; works more often with a login.
async fn from_api(web: &WebClient, name: &str, cookies: &str) -> Result<Card, FetchError> {
    let mut address = Url::parse("https://www.instagram.com/api/v1/users/web_profile_info/")
        .map_err(|error| FetchError::from_text(error.to_string()))?;
    address.query_pairs_mut().append_pair("username", name);
    let mut call = web.get(address.as_str()).header("x-ig-app-id", WEB_APP_ID);
    if !cookies.is_empty() {
        call = call.header("cookie", cookies);
    }
    let answer: Value =
        serde_json::from_str(&call.text().await?).map_err(|_| FetchError::from_text("login required"))?;
    parse_api(&answer).ok_or_else(|| FetchError::from_text("profile not found"))
}

fn parse_api(answer: &Value) -> Option<Card> {
    let user = answer.pointer("/data/user")?;
    let text = |key: &str| user.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_owned();
    let count = |key: &str| user.pointer(&format!("/{key}/count")).and_then(Value::as_u64).unwrap_or(0);
    let username = text("username");
    let name = match text("full_name") {
        name if name.is_empty() => username.clone(),
        name => name,
    };
    let picture = Some(text("profile_pic_url_hd"))
        .filter(|url| !url.is_empty())
        .or_else(|| Some(text("profile_pic_url")).filter(|url| !url.is_empty()))?;
    let mut caption = format!(
        "👤 {name}\n👥 {} Followers · {} Following · {} Posts",
        human_count(count("edge_followed_by")),
        human_count(count("edge_follow")),
        human_count(count("edge_owner_to_timeline_media")),
    );
    let biography = text("biography");
    if !biography.is_empty() {
        caption = format!("{caption}\n\n{biography}");
    }
    Some(Card { picture, title: format!("{name} (@{username})"), caption })
}

/// Content of `<meta property="..." content="...">`.
pub fn meta(page: &str, property: &str) -> Option<String> {
    static TAG: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r#"<meta\s+(?:property|name)="([^"]+)"\s+content="([^"]*)""#).ok());
    TAG.as_ref()?
        .captures_iter(page)
        .find(|tag| &tag[1] == property)
        .map(|tag| unescape_html(&tag[2]))
        .filter(|content| !content.trim().is_empty())
}

/// "146K Followers, 200 Following, 88 Posts - See Instagram photos and videos
/// from Jane Doe (@janedoe)" becomes a card; anything else stays as it is.
fn caption(description: &str) -> String {
    static FORMAT: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(
            r"^([\d.,KMkm]+) Followers, ([\d.,KMkm]+) Following, ([\d.,KMkm]+) Posts - See Instagram photos and videos from (.+) \(@[^)]+\)$",
        )
        .ok()
    });
    match FORMAT.as_ref().and_then(|format| format.captures(description)) {
        Some(part) => {
            format!("👤 {}\n👥 {} Followers · {} Following · {} Posts", &part[4], &part[1], &part[2], &part[3])
        }
        None => description.to_owned(),
    }
}

/// The few entities that occur in page metadata.
pub fn unescape_html(text: &str) -> String {
    static ENTITY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"&(#x?[0-9a-fA-F]+|[a-zA-Z]+);").ok());
    let Some(entity) = ENTITY.as_ref() else {
        return text.to_owned();
    };
    entity
        .replace_all(text, |found: &regex::Captures<'_>| {
            let name = &found[1];
            let code = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")).map_or_else(
                || name.strip_prefix('#').and_then(|digits| digits.parse().ok()),
                |digits| u32::from_str_radix(digits, 16).ok(),
            );
            match (name, code.and_then(char::from_u32)) {
                (_, Some(letter)) => letter.to_string(),
                ("amp", _) => "&".to_owned(),
                ("lt", _) => "<".to_owned(),
                ("gt", _) => ">".to_owned(),
                ("quot", _) => "\"".to_owned(),
                ("apos", _) => "'".to_owned(),
                ("nbsp", _) => " ".to_owned(),
                _ => found[0].to_owned(),
            }
        })
        .into_owned()
}

/// Turns a cookies.txt file into a Cookie header for one site.
fn cookie_header(file: &str, domain: &str) -> String {
    file.lines()
        .map(|line| line.strip_prefix("#HttpOnly_").unwrap_or(line))
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let fields: Vec<_> = line.split('\t').collect();
            let [host, _, _, _, _, name, value] = fields.as_slice() else {
                return None;
            };
            let host = host.trim_start_matches('.');
            (host == domain || host.ends_with(&format!(".{domain}"))).then(|| format!("{name}={value}"))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_profiles_from_posts() {
        for (url, expected) in [
            ("https://www.instagram.com/janedoe/", true),
            ("https://instagram.com/janedoe", true),
            ("https://www.instagram.com/janedoe/?hl=en", true),
            ("https://www.instagram.com/p/Cabc123/", false),
            ("https://www.instagram.com/reel/Cabc123/", false),
            ("https://www.instagram.com/stories/janedoe/", false),
            ("https://www.instagram.com/janedoe/p/Cabc123/", false),
            ("https://www.instagram.com/explore/", false),
            ("https://www.instagram.com/", false),
        ] {
            assert_eq!(is_profile(url), expected, "{url}");
        }
    }

    #[test]
    fn builds_the_card_text() {
        assert_eq!(
            caption(
                "146K Followers, 200 Following, 88 Posts - See Instagram photos and videos from Jane Doe (@janedoe)"
            ),
            "👤 Jane Doe\n👥 146K Followers · 200 Following · 88 Posts"
        );
        assert_eq!(caption("unparseable text"), "unparseable text");
    }

    #[test]
    fn reads_page_metadata() {
        let page = r#"<meta property="og:image" content="https://example.com/pic.jpg"><meta property="og:description" content="hi &amp; bye"><meta name="author" content="&#x1F600;&#39;">"#;
        assert_eq!(meta(page, "og:image").as_deref(), Some("https://example.com/pic.jpg"));
        assert_eq!(meta(page, "og:description").as_deref(), Some("hi & bye"));
        assert_eq!(meta(page, "author").as_deref(), Some("😀'"));
        assert_eq!(meta(page, "og:video"), None);
        assert_eq!(unescape_html("a &unknown; b"), "a &unknown; b");
    }

    #[test]
    fn reads_the_website_answer() {
        let answer = serde_json::json!({"data": {"user": {
            "username": "janedoe", "full_name": "Jane Doe", "biography": "Hi there", "profile_pic_url_hd": "https://e.com/hd.jpg",
            "edge_followed_by": {"count": 146_400}, "edge_follow": {"count": 200}, "edge_owner_to_timeline_media": {"count": 88}
        }}});
        let card = parse_api(&answer).unwrap();
        assert_eq!(card.picture, "https://e.com/hd.jpg");
        assert_eq!(card.title, "Jane Doe (@janedoe)");
        assert_eq!(card.caption, "👤 Jane Doe\n👥 146K Followers · 200 Following · 88 Posts\n\nHi there");
        assert_eq!(parse_api(&serde_json::json!({"data": {"user": null}})), None);
    }

    #[test]
    fn picks_the_cookies_of_the_site() {
        let file = "# Netscape HTTP Cookie File\n.instagram.com\tTRUE\t/\tTRUE\t1\tsessionid\tabc\n#HttpOnly_.instagram.com\tTRUE\t/\tTRUE\t1\tcsrf\tx\n.other.com\tTRUE\t/\tTRUE\t1\ta\tb\n.notinstagram.com\tTRUE\t/\tTRUE\t1\tc\td\n";
        assert_eq!(cookie_header(file, "instagram.com"), "sessionid=abc; csrf=x");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn picture_posts_are_saved_as_thumbnails() {
        let dir = tempfile::tempdir().unwrap();
        let request = super::super::ytdlp::tests::request_with(
            dir.path(),
            r#"case "$*" in *--write-thumbnail*) while [ $# -gt 0 ]; do [ "$1" = --output ] && OUT=$(dirname "$2"); shift; done
echo b > $OUT/002-b.jpg; echo a > $OUT/001-a.jpg; echo x > $OUT/note.txt; exit 1 ;; esac
echo 'ERROR: [Instagram] abc: No video formats found!' >&2; exit 1"#,
        );
        let files = post(&request).await.unwrap();
        let names: Vec<_> = files.iter().map(|file| file.path.file_name().unwrap().to_owned()).collect();
        assert_eq!(names, ["001-a.jpg", "002-b.jpg"]);
    }
}
