//! Reads web pages for the sites that need more than yt-dlp.
//!
//! Links come from strangers, so this client only talks to public addresses:
//! a link must never reach services on this machine or in its network.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;
use tokio::io::AsyncWriteExt;
use url::{Host, Url};

use super::FetchError;

/// Some pages leave out the video for clients that don't look like a browser.
pub const BROWSER: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/151.0.0.0 Safari/537.36";

/// The rest of what a browser says when someone opens a link. Some sites answer
/// 403 without it.
const BROWSER_HEADERS: &[(&str, &str)] = &[
    ("accept", "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8"),
    ("accept-language", "en-US,en;q=0.9"),
    ("sec-fetch-dest", "document"),
    ("sec-fetch-mode", "navigate"),
    ("sec-fetch-site", "none"),
    ("sec-fetch-user", "?1"),
    ("upgrade-insecure-requests", "1"),
];

/// Pages are a few hundred KB; anything far beyond that isn't a page.
const PAGE_LIMIT: usize = 8 << 20;

#[derive(Clone)]
pub struct WebClient {
    http: reqwest::Client,
}

impl WebClient {
    /// `proxy` is an http://, https://, socks5:// or socks5h:// address.
    pub fn new(proxy: Option<&str>) -> reqwest::Result<Self> {
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(15))
            .no_proxy()
            .redirect(Policy::custom(|attempt| {
                if attempt.previous().len() >= 10 {
                    attempt.error("too many redirects")
                } else if is_plain_web_address(attempt.url()) {
                    attempt.follow()
                } else {
                    attempt.error("redirect to a forbidden address")
                }
            }));
        builder = match proxy {
            Some(proxy) => builder.proxy(reqwest::Proxy::all(proxy)?),
            None => builder.dns_resolver(Arc::new(PublicOnly)),
        };
        Ok(Self { http: builder.build()? })
    }

    pub fn get(&self, url: &str) -> Get<'_> {
        let headers = [("user-agent", BROWSER)].iter().chain(BROWSER_HEADERS);
        Get {
            client: self,
            url: url.to_owned(),
            headers: headers.map(|(name, value)| (*name, (*value).to_owned())).collect(),
        }
    }
}

/// One request; add headers, then read it as text or save it to a file.
pub struct Get<'a> {
    client: &'a WebClient,
    url: String,
    headers: Vec<(&'static str, String)>,
}

impl Get<'_> {
    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.retain(|(known, _)| *known != name);
        self.headers.push((name, value.into()));
        self
    }

    async fn send(self) -> Result<reqwest::Response, FetchError> {
        let failed = |error: reqwest::Error| FetchError::from_text(describe(error));
        let url = Url::parse(&self.url).map_err(|error| FetchError::from_text(error.to_string()))?;
        if !is_plain_web_address(&url) {
            return Err(FetchError::from_text("that address isn't allowed"));
        }
        let mut request = self.client.http.get(url);
        for (name, value) in self.headers {
            request = request.header(name, value);
        }
        let response = request.send().await.map_err(failed)?;
        if !response.status().is_success() {
            return Err(FetchError::from_text(format!("HTTP {}", response.status().as_u16())));
        }
        Ok(response)
    }

    pub async fn text(self) -> Result<String, FetchError> {
        let mut response = self.send().await?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| FetchError::from_text(describe(error)))? {
            body.extend_from_slice(&chunk);
            if body.len() >= PAGE_LIMIT {
                body.truncate(PAGE_LIMIT);
                break;
            }
        }
        Ok(String::from_utf8_lossy(&body).into_owned())
    }

    pub async fn save(self, target: &Path, limit: u64) -> Result<(), FetchError> {
        let on_disk = |error: std::io::Error| FetchError::from_text(format!("can't write the file: {error}"));
        let mut response = self.send().await?;
        let mut file = tokio::fs::File::create(target).await.map_err(on_disk)?;
        let mut size = 0;
        while let Some(chunk) = response.chunk().await.map_err(|error| FetchError::from_text(describe(error)))? {
            size += chunk.len() as u64;
            if size > limit {
                return Err(FetchError::new(super::ErrorKind::TooLarge, "the file is larger than expected"));
            }
            file.write_all(&chunk).await.map_err(on_disk)?;
        }
        file.flush().await.map_err(on_disk)
    }
}

/// The error with its causes, but without the address, which may hold secrets.
fn describe(error: reqwest::Error) -> String {
    let error = error.without_url();
    let mut text = error.to_string();
    let mut cause = std::error::Error::source(&error);
    while let Some(next) = cause {
        text = format!("{text}: {next}");
        cause = next.source();
    }
    text
}

/// Refuses links that lead to this machine or a private network.
pub async fn check_public(raw_url: &str) -> Result<(), FetchError> {
    let refused = || FetchError::from_text("that address isn't allowed");
    let url = Url::parse(raw_url).map_err(|_| refused())?;
    if !is_plain_web_address(&url) {
        return Err(refused());
    }
    if let Some(Host::Domain(name)) = url.host() {
        let addresses =
            lookup(name).await.map_err(|error| FetchError::from_text(format!("can't resolve {name}: {error}")))?;
        if addresses.is_empty() {
            return Err(refused());
        }
    }
    Ok(())
}

/// http(s) on the usual ports, and not a private IP address.
fn is_plain_web_address(url: &Url) -> bool {
    matches!((url.scheme(), url.port()), ("http" | "https", None | Some(80 | 443)))
        && match url.host() {
            Some(Host::Domain(name)) => {
                let last = name.trim_end_matches('.').rsplit('.').next();
                name.contains('.') && !matches!(last, Some("localhost" | "local" | "internal"))
            }
            Some(Host::Ipv4(address)) => is_public(IpAddr::V4(address)),
            Some(Host::Ipv6(address)) => is_public(IpAddr::V6(address)),
            None => false,
        }
}

async fn lookup(name: &str) -> std::io::Result<Vec<SocketAddr>> {
    let addresses: Vec<_> = tokio::net::lookup_host((name, 0)).await?.collect();
    if addresses.iter().any(|address| !is_public(address.ip())) {
        return Ok(Vec::new());
    }
    Ok(addresses)
}

/// Checks every name again at connection time, including after redirects.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let addresses = lookup(name.as_str()).await?;
            if addresses.is_empty() {
                return Err("the name doesn't lead to a public address".into());
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => is_public_v6(address),
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !(address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_multicast()
        || address.is_broadcast()
        || address.is_documentation()
        || a == 0
        || a >= 240
        // Carrier-grade NAT, protocol assignments, benchmarking
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19)))
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    if let Some(address) = address.to_ipv4_mapped() {
        return is_public_v4(address);
    }
    let first = address.segments()[0];
    // Only 2000::/3 is handed out for the public internet. The rest of the
    // test excludes documentation, 6to4 and Teredo addresses, which can wrap
    // a private IPv4 address.
    (first & 0xe000) == 0x2000 && first != 0x2002 && !(first == 0x2001 && matches!(address.segments()[1], 0 | 0xdb8))
}

/// Turns a cookies.txt file into a Cookie header for one site.
pub fn cookie_header(file: &str, domain: &str) -> String {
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
    fn private_addresses_are_refused() {
        for address in [
            "127.0.0.1",
            "10.0.0.1",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "0.0.0.0",
            "100.64.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "198.18.0.1",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "::ffff:127.0.0.1",
            "2002:7f00:1::",
            "2001:db8::1",
        ] {
            assert!(!is_public(address.parse().unwrap()), "{address}");
        }
        for address in ["1.1.1.1", "8.8.4.4", "2606:4700:4700::1111", "::ffff:8.8.8.8"] {
            assert!(is_public(address.parse().unwrap()), "{address}");
        }
    }

    #[test]
    fn only_plain_web_addresses() {
        let allowed = |url: &str| is_plain_web_address(&Url::parse(url).unwrap());
        assert!(allowed("https://example.com/a"));
        assert!(allowed("http://example.com:80/a"));
        for url in [
            "http://127.0.0.1/",
            "http://[::1]/",
            "http://example.com:8081/",
            "http://localhost/",
            "http://xhamster.localhost/",
            "file:///etc/passwd",
            "http://2130706433/",
        ] {
            assert!(!allowed(url), "{url}");
        }
    }

    #[test]
    fn every_kind_of_proxy_the_settings_allow_works() {
        for proxy in ["http://h:1", "https://h:1", "socks5://h:1", "socks5h://user:password@h:1"] {
            assert!(WebClient::new(Some(proxy)).is_ok(), "{proxy}");
        }
        assert!(WebClient::new(None).is_ok());
    }

    #[tokio::test]
    async fn names_that_lead_home_are_refused() {
        assert!(check_public("http://localhost/x").await.is_err());
        assert!(check_public("https://127.0.0.1/x").await.is_err());
        assert!(check_public("nonsense").await.is_err());
    }
}
