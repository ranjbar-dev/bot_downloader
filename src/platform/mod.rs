//! The sites the bot can download from.
//!
//! Most sites work through yt-dlp as they are; adding one is a single line in
//! [`SITES`]. A few need help first, e.g. because yt-dlp's own support for them
//! is broken. Those have a module of their own that finds the real media
//! address and then hands it to yt-dlp.

mod facebook;
mod html;
mod instagram;
mod pornflip;
mod pornzog;
mod reddit;
mod spotify;
mod tube8;
mod web;
mod xhamster;
mod xmoviesforyou;
mod ytdlp;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use url::Url;

pub use web::{WebClient, check_public};

use crate::media::MediaKind;
use crate::util::wildcard_match;

/// The mode in which an Instagram profile link shows a profile card. It takes
/// the place of a video quality in the file key.
pub const PROFILE: &str = "profile";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    YtDlp,
    /// Picks the best version that still fits into a Telegram upload.
    Pornhub,
    Instagram,
    Facebook,
    Reddit,
    Pinterest,
    SoundCloud,
    Spotify,
    XHamster,
    PornFlip,
    PornZog,
    Tube8,
    XMoviesForYou,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Site {
    /// Stored with every download; never change it.
    pub name: &'static str,
    pub label: &'static str,
    /// Exact host names, or patterns with `*` for sites that keep moving.
    hosts: &'static [&'static str],
    method: Method,
    /// The most files one post can have.
    items: u32,
}

const fn site(name: &'static str, label: &'static str, hosts: &'static [&'static str], method: Method) -> Site {
    Site { name, label, hosts, method, items: 1 }
}

/// Pinterest has a domain of its own in many countries.
const PINTEREST: &[&str] = &[
    "pin.it",
    "pinterest.com",
    "*.pinterest.com",
    "*pinterest.at",
    "*pinterest.be",
    "*pinterest.ca",
    "*pinterest.ch",
    "*pinterest.cl",
    "*pinterest.co.kr",
    "*pinterest.co.uk",
    "*pinterest.com.au",
    "*pinterest.com.mx",
    "*pinterest.de",
    "*pinterest.dk",
    "*pinterest.es",
    "*pinterest.fr",
    "*pinterest.ie",
    "*pinterest.in",
    "*pinterest.it",
    "*pinterest.jp",
    "*pinterest.nl",
    "*pinterest.nz",
    "*pinterest.ph",
    "*pinterest.pt",
    "*pinterest.ru",
    "*pinterest.se",
];

/// Telegram plays M4A and MP3 as music; anything else becomes MP3.
const MUSIC: &[&str] = &["-f", "ba[ext=m4a]/ba[ext=mp3]/ba/b", "-x", "--audio-format", "m4a>m4a/mp3>mp3/mp3"];

pub const SITES: &[Site] = &[
    site("instagram", "Instagram", &["instagram.com", "www.instagram.com", "instagr.am"], Method::Instagram).album(20),
    site(
        "x",
        "X (Twitter)",
        &[
            "x.com",
            "www.x.com",
            "m.x.com",
            "mobile.x.com",
            "twitter.com",
            "www.twitter.com",
            "m.twitter.com",
            "mobile.twitter.com",
        ],
        Method::YtDlp,
    )
    .album(10),
    site(
        "tiktok",
        "TikTok",
        &["tiktok.com", "www.tiktok.com", "m.tiktok.com", "vm.tiktok.com", "vt.tiktok.com"],
        Method::YtDlp,
    ),
    site(
        "youtube",
        "YouTube",
        &["youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com", "youtu.be"],
        Method::YtDlp,
    ),
    site(
        "facebook",
        "Facebook",
        &["facebook.com", "www.facebook.com", "m.facebook.com", "web.facebook.com", "fb.com", "www.fb.com", "fb.watch"],
        Method::Facebook,
    )
    .album(10),
    site("reddit", "Reddit", &["reddit.com", "*.reddit.com", "redd.it", "v.redd.it", "i.redd.it"], Method::Reddit)
        .album(20),
    site("pinterest", "Pinterest", PINTEREST, Method::Pinterest),
    site(
        "soundcloud",
        "SoundCloud",
        &["soundcloud.com", "www.soundcloud.com", "m.soundcloud.com", "on.soundcloud.com"],
        Method::SoundCloud,
    ),
    site("pornhub", "Pornhub", &["pornhub.com", "www.pornhub.com", "pornhub.org", "www.pornhub.org"], Method::Pornhub),
    site("xhamster", "xHamster", &["*xhamster*", "*xhday.*", "*xhvid.*"], Method::XHamster),
    site("wow", "wow.xxx", &["wow.xxx", "www.wow.xxx", "wowxxx.to", "www.wowxxx.to"], Method::YtDlp),
    site("pornflip", "PornFlip", &["pornflip.com", "www.pornflip.com"], Method::PornFlip),
    site("pornzog", "PornZog", &["pornzog.com", "www.pornzog.com"], Method::PornZog),
    site("xxbrits", "XXBrits", &["xxbrits.com", "www.xxbrits.com"], Method::YtDlp),
    site("foxtube", "FoxTube", &["foxtube.com", "www.foxtube.com"], Method::YtDlp),
    site("tube8", "Tube8", &["tube8.fr", "www.tube8.fr"], Method::Tube8),
    site("inxxx", "InXXX", &["inxxx.com", "www.inxxx.com"], Method::YtDlp),
    site("fpo", "FPO", &["fpo.xxx", "www.fpo.xxx"], Method::YtDlp),
    site("xmoviesforyou", "XMoviesForYou", &["xmoviesforyou.com", "www.xmoviesforyou.com"], Method::XMoviesForYou),
    site("spotify", "Spotify", &["open.spotify.com", "spotify.com"], Method::Spotify),
];

/// Any other address. Only the admin can use this, from the dashboard.
pub const OTHER: Site = site("other", "Other site", &[], Method::YtDlp);

/// Finds the site a link belongs to.
pub fn find(raw_url: &str) -> Option<&'static Site> {
    let url = Url::parse(raw_url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    SITES.iter().find(|site| site.matches(&url))
}

pub fn by_name(name: &str) -> Option<&'static Site> {
    if name == OTHER.name {
        return Some(&OTHER);
    }
    SITES.iter().find(|site| site.name == name)
}

impl Site {
    const fn album(mut self, items: u32) -> Self {
        self.items = items;
        self
    }

    pub const fn items(&self) -> u32 {
        self.items
    }

    fn matches(&self, url: &Url) -> bool {
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        self.hosts.iter().any(|pattern| wildcard_match(pattern, &host))
            // Playlists and albums can't be turned into one song.
            && (self.method != Method::Spotify || url.path().contains("/track/"))
    }

    /// The site whose cookies and proxy count. Spotify's songs come from YouTube.
    pub fn access_name(&self) -> &'static str {
        if self.method == Method::Spotify { "youtube" } else { self.name }
    }

    /// "profile" for links that show a person rather than a post, else empty.
    pub fn quality(&self, raw_url: &str) -> &'static str {
        if self.method == Method::Instagram && instagram::is_profile(raw_url) { PROFILE } else { "" }
    }

    /// Downloads everything behind a link into `request.dir`. Dropping the
    /// future stops the download and all its helper programs.
    pub async fn fetch(&self, request: &Request) -> Result<Vec<Fetched>, FetchError> {
        let files = match self.method {
            Method::Instagram if request.quality == PROFILE => instagram::profile(request).await?,
            Method::Instagram | Method::Pinterest => ytdlp::fetch_or_pictures(request).await?,
            Method::Facebook => facebook::fetch(request).await?,
            Method::Reddit => reddit::fetch(request).await?,
            Method::SoundCloud => {
                ytdlp::fetch(request, &request.url, &MUSIC.iter().map(|&part| part.to_owned()).collect::<Vec<_>>())
                    .await?
            }
            Method::YtDlp => ytdlp::fetch(request, &request.url, &[]).await?,
            Method::Pornhub => ytdlp::fetch_fitting(request).await?,
            Method::Spotify => spotify::fetch(request).await?,
            Method::XHamster => xhamster::fetch(request).await?,
            Method::PornFlip => pornflip::fetch(request).await?,
            Method::PornZog => pornzog::fetch(request).await?,
            Method::Tube8 => tube8::fetch(request).await?,
            Method::XMoviesForYou => xmoviesforyou::fetch(request).await?,
        };
        if files.is_empty() {
            return Err(FetchError::new(ErrorKind::Unsupported, "nothing was downloaded"));
        }
        // On sites it doesn't know, yt-dlp guesses, and sometimes "finds" an
        // icon or a script. Nobody wants that as their video.
        if let Some(file) = files.iter().find(|file| !is_media(&file.path)) {
            let name = file.path.file_name().unwrap_or_default().to_string_lossy();
            return Err(FetchError::new(ErrorKind::Unsupported, format!("no video found, only {name}")));
        }
        Ok(files)
    }
}

/// File types that come from web pages rather than from players.
fn is_media(path: &Path) -> bool {
    const OTHERS: &[&str] = &[
        "svg",
        "html",
        "htm",
        "php",
        "js",
        "json",
        "css",
        "txt",
        "xml",
        "ico",
        "mhtml",
        "vtt",
        "srt",
        "unknown_video",
    ];
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    !OTHERS.contains(&extension.as_str())
}

/// Everything a site needs to know for one download.
pub struct Request {
    pub url: String,
    pub quality: String,
    /// Empty directory for the finished files.
    pub dir: PathBuf,
    /// Scratch space for helper programs, removed afterwards.
    pub work_dir: PathBuf,
    pub ytdlp: PathBuf,
    /// Shared between downloads: yt-dlp's own small cache.
    pub ytdlp_cache: PathBuf,
    pub web: WebClient,
    /// A cookies.txt of an account on this site.
    pub cookies: Option<PathBuf>,
    pub proxy: Option<String>,
    /// Where to ask for another exit address of the proxy.
    pub proxy_renew_url: Option<String>,
    /// More files than this mean that it isn't one post.
    pub items: u32,
    /// What still fits into a Telegram upload.
    pub telegram_limit: u64,
    /// Nothing bigger than this is downloaded at all.
    pub size_limit: u64,
    pub progress: Arc<dyn Fn(Transfer) + Send + Sync>,
}

/// How far a download is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Transfer {
    pub percent: u8,
    pub done: Option<u64>,
    pub total: Option<u64>,
    /// Bytes per second.
    pub speed: Option<u64>,
    /// Seconds left.
    pub eta: Option<u64>,
}

/// One downloaded file, before it goes into the cache.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fetched {
    pub path: PathBuf,
    pub title: Option<String>,
    pub performer: Option<String>,
    pub caption: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration: Option<u32>,
}

impl Fetched {
    pub fn at(path: impl AsRef<Path>) -> Self {
        Self { path: path.as_ref().to_owned(), ..Self::default() }
    }

    pub fn kind(&self) -> MediaKind {
        MediaKind::of(&self.path)
    }
}

/// Why a download failed, in groups that make sense to an admin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    LoginNeeded,
    Blocked,
    NotFound,
    Region,
    TooLarge,
    /// A playlist, a profile or a board instead of one post.
    List,
    Unsupported,
    Network,
    Other,
}

impl ErrorKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LoginNeeded => "login",
            Self::Blocked => "blocked",
            Self::NotFound => "not_found",
            Self::Region => "region",
            Self::TooLarge => "too_large",
            Self::List => "list",
            Self::Unsupported => "unsupported",
            Self::Network => "network",
            Self::Other => "other",
        }
    }

    /// Sorts a message from yt-dlp or a site into one of the groups.
    fn of(message: &str) -> Self {
        const GROUPS: &[(ErrorKind, &[&str])] = &[
            (ErrorKind::TooLarge, &["max-filesize", "larger than"]),
            (
                ErrorKind::Region,
                &["your country", "your location", "geo restrict", "geo-restrict", "not available from your"],
            ),
            (
                ErrorKind::Blocked,
                &[
                    "not a bot",
                    "captcha",
                    "cloudflare",
                    "error 403",
                    "http 403",
                    "forbidden",
                    "error 429",
                    "too many requests",
                    "blocked",
                ],
            ),
            (
                ErrorKind::LoginNeeded,
                &[
                    "log in",
                    "login",
                    "logged-in",
                    "sign in",
                    "private",
                    "registered users",
                    "members-only",
                    "age-restricted",
                    "authentication",
                    "empty media response",
                ],
            ),
            (
                ErrorKind::NotFound,
                &[
                    "error 404",
                    "http 404",
                    "error 410",
                    "http 410",
                    "unavailable",
                    "not found",
                    "removed",
                    "deleted",
                    "does not exist",
                    "no longer",
                ],
            ),
            (
                ErrorKind::Network,
                &["timed out", "timeout", "connection", "resolve", "temporary failure", "network", "error 5", "http 5"],
            ),
            (
                ErrorKind::Unsupported,
                &[
                    "unsupported url",
                    "no video",
                    "unable to extract",
                    "requested format",
                    "drm",
                    "nothing was downloaded",
                ],
            ),
        ];
        let message = message.to_ascii_lowercase();
        GROUPS
            .iter()
            .find(|(_, words)| words.iter().any(|word| message.contains(word)))
            .map_or(Self::Other, |(kind, _)| *kind)
    }
}

#[derive(Clone, Debug, thiserror::Error)]
#[error("{detail}")]
pub struct FetchError {
    pub kind: ErrorKind,
    pub detail: String,
}

impl FetchError {
    pub fn new(kind: ErrorKind, detail: impl Into<String>) -> Self {
        Self { kind, detail: detail.into() }
    }

    /// Works out the kind from the text.
    pub fn from_text(detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self { kind: ErrorKind::of(&detail), detail }
    }

    /// Puts what was being tried in front of the message.
    #[must_use]
    pub fn during(self, step: &str) -> Self {
        Self { detail: format!("{step}: {}", self.detail), ..self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(url: &str) -> Option<&'static str> {
        find(url).map(|site| site.name)
    }

    #[test]
    fn x_links() {
        for url in [
            "https://x.com/r0f0ell/status/2096875398680162465?s=46",
            "https://www.x.com/user/status/123/video/1",
            "https://m.x.com/user/status/123",
            "https://mobile.x.com/user/status/123",
            "https://twitter.com/user/status/123",
            "https://www.twitter.com/user/status/123",
            "https://m.twitter.com/user/status/123",
            "https://mobile.twitter.com/user/status/123?s=20",
            "https://X.COM/i/web/status/123",
        ] {
            assert_eq!(found(url), Some("x"), "{url}");
        }
        for url in [
            "https://example.com/?url=https://x.com/user/status/123",
            "https://x.com.example.com/user/status/123",
            "https://twitter.com.example.com/user/status/123",
            "https://notx.com/user/status/123",
            "https://x.com@example.com/user/status/123",
            "ftp://x.com/user/status/123",
        ] {
            assert_eq!(found(url), None, "{url}");
        }
    }

    #[test]
    fn every_site_is_reachable() {
        for (url, name) in [
            ("https://www.instagram.com/p/abc/", "instagram"),
            ("https://instagr.am/p/abc/", "instagram"),
            ("https://vm.tiktok.com/abc", "tiktok"),
            ("https://youtu.be/abc", "youtube"),
            ("https://music.youtube.com/watch?v=abc", "youtube"),
            ("https://www.facebook.com/reel/1", "facebook"),
            ("https://fb.watch/abc", "facebook"),
            ("https://www.reddit.com/r/aww/comments/1/x/", "reddit"),
            ("https://old.reddit.com/r/aww/comments/1/x/", "reddit"),
            ("https://v.redd.it/abc", "reddit"),
            ("https://www.pinterest.com/pin/1/", "pinterest"),
            ("https://br.pinterest.com/pin/1/", "pinterest"),
            ("https://www.pinterest.co.uk/pin/1/", "pinterest"),
            ("https://pin.it/abc", "pinterest"),
            ("https://soundcloud.com/a/b", "soundcloud"),
            ("https://on.soundcloud.com/abc", "soundcloud"),
            ("https://www.pornhub.org/view_video.php?viewkey=1", "pornhub"),
            ("https://ge.xhamster46.desi/videos/slug", "xhamster"),
            ("https://xhvid.com/videos/slug", "xhamster"),
            ("https://wowxxx.to/1", "wow"),
            ("https://pornflip.com/1", "pornflip"),
            ("https://pornzog.com/1", "pornzog"),
            ("https://www.xxbrits.com/1", "xxbrits"),
            ("https://foxtube.com/1", "foxtube"),
            ("https://www.tube8.fr/1", "tube8"),
            ("https://inxxx.com/1", "inxxx"),
            ("https://www.fpo.xxx/1", "fpo"),
            ("https://xmoviesforyou.com/1", "xmoviesforyou"),
            ("https://open.spotify.com/intl-de/track/abc", "spotify"),
        ] {
            assert_eq!(found(url), Some(name), "{url}");
        }
        assert_eq!(found("https://open.spotify.com/playlist/abc"), None);
        assert_eq!(found("not a link"), None);
        assert_eq!(found("https://pinterest.com.example.org/pin/1"), None);
        assert_eq!(found("https://notreddit.com/r/x"), None);
        assert_eq!(SITES.len(), 20);
        for site in SITES {
            assert_eq!(by_name(site.name), Some(site));
        }
        assert_eq!(by_name("other"), Some(&OTHER));
        assert_eq!(by_name("nope"), None);
    }

    #[test]
    fn profile_links_have_their_own_mode() {
        let instagram = by_name("instagram").unwrap();
        assert_eq!(instagram.quality("https://www.instagram.com/janedoe/"), "profile");
        assert_eq!(instagram.quality("https://www.instagram.com/p/abc/"), "");
        assert_eq!(by_name("x").unwrap().quality("https://x.com/janedoe"), "");
    }

    #[test]
    fn spotify_shares_the_access_to_youtube() {
        assert_eq!(by_name("spotify").unwrap().access_name(), "youtube");
        for site in SITES.iter().filter(|site| site.name != "spotify") {
            assert_eq!(site.access_name(), site.name);
        }
    }

    #[test]
    fn icons_and_scripts_are_no_videos() {
        for (name, expected) in [
            ("001-a.mp4", true),
            ("001-a.JPG", true),
            ("001-a", true),
            ("001-userAvatar.svg", false),
            ("001-x.PHP", false),
        ] {
            assert_eq!(is_media(Path::new(name)), expected, "{name}");
        }
    }

    #[test]
    fn errors_are_grouped() {
        for (text, kind) in [
            ("ERROR: [youtube] abc: Sign in to confirm you’re not a bot.", ErrorKind::Blocked),
            ("ERROR: unable to download video data: HTTP Error 403: Forbidden", ErrorKind::Blocked),
            ("ERROR: [Instagram] abc: Instagram sent an empty media response", ErrorKind::LoginNeeded),
            ("This video is private", ErrorKind::LoginNeeded),
            ("ERROR: Video unavailable. This video has been removed", ErrorKind::NotFound),
            ("The uploader has not made this video available in your country", ErrorKind::Region),
            ("HTTP Error 404: Not Found", ErrorKind::NotFound),
            ("Read timed out.", ErrorKind::Network),
            ("Unsupported URL: https://x", ErrorKind::Unsupported),
            ("File is larger than max-filesize", ErrorKind::TooLarge),
            ("something else", ErrorKind::Other),
        ] {
            assert_eq!(ErrorKind::of(text), kind, "{text}");
        }
        let error = FetchError::from_text("HTTP 404").during("video page");
        assert_eq!((error.kind, error.to_string().as_str()), (ErrorKind::NotFound, "video page: HTTP 404"));
    }
}
