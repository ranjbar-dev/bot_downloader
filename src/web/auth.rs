//! Signing in to the dashboard.
//!
//! Passwords are stored as argon2id hashes. A session is a random token in a
//! cookie that scripts can't read and other sites can't send along. Requests
//! that change something also need a header that only our own page can set.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, header};
use tokio::sync::Semaphore;
use tokio::time::Instant;
use tracing::{info, warn};

use super::Failure;
use crate::app::App;
use crate::util::{now, random_token, sha256_hex, shorten};

/// The prefix makes browsers insist on HTTPS and on exactly this host.
const COOKIE: &str = "__Host-igsave";
const DAY: i64 = 86_400;
/// A session ends this long after the login, and earlier if it isn't used.
const LONGEST: i64 = 30 * DAY;
const IDLE: i64 = 7 * DAY;

const FREE_ATTEMPTS: u32 = 5;
const FIRST_LOCK: Duration = Duration::from_secs(60);
const LONGEST_LOCK: Duration = Duration::from_secs(3600);

pub struct Auth {
    failures: Mutex<HashMap<IpAddr, Failures>>,
    /// Checking a password takes 19 MB; a flood of logins must not add up.
    checks: Semaphore,
}

struct Failures {
    count: u32,
    last: Instant,
    locked_until: Option<Instant>,
}

impl Default for Auth {
    fn default() -> Self {
        Self { failures: Mutex::default(), checks: Semaphore::new(2) }
    }
}

/// A signed-in admin; handlers that take one are closed to everyone else.
pub struct Admin {
    pub id: i64,
    pub username: String,
    session: String,
}

impl FromRequestParts<Arc<App>> for Admin {
    type Rejection = Failure;

    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Failure> {
        if !matches!(parts.method, Method::GET | Method::HEAD) {
            check_own_page(&parts.headers)?;
        }
        let signed_out = || Failure::unauthorized("Please sign in.");
        let token = cookie(&parts.headers).ok_or_else(signed_out)?;
        let hash = sha256_hex(token);
        let session = app.db.session(hash).await?.ok_or_else(signed_out)?;
        let now = now();
        if now - session.created_at >= LONGEST || now - session.last_seen >= IDLE {
            app.db.end_session(session.token_hash).await?;
            return Err(signed_out());
        }
        if now - session.last_seen > 60 {
            app.db.touch_session(session.token_hash.clone(), now).await?;
        }
        Ok(Self { id: session.admin_id, username: session.username, session: session.token_hash })
    }
}

/// Other sites can't add this header without asking first, and we never agree.
pub fn check_own_page(headers: &HeaderMap) -> Result<(), Failure> {
    let text = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let same_origin = text("origin")
        .is_none_or(|origin| origin.split_once("://").map(|(_, host)| host) == text(header::HOST.as_str()));
    if text("x-requested-with") == Some("igsave") && same_origin {
        Ok(())
    } else {
        Err(Failure::forbidden("This request didn't come from the dashboard."))
    }
}

fn cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .map(|(_, value)| value)
}

fn cookie_text(token: &str, seconds: i64) -> String {
    format!("{COOKIE}={token}; Path=/; Max-Age={seconds}; Secure; HttpOnly; SameSite=Strict")
}

/// The visitor's address. The header is only believed from our own proxy.
pub struct ClientIp(pub IpAddr);

impl<S: Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    fn from_request_parts(parts: &mut Parts, _: &S) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map_or(IpAddr::V6(Ipv6Addr::UNSPECIFIED), |info| info.0.ip());
        std::future::ready(Ok(Self(client_ip(peer, &parts.headers))))
    }
}

fn client_ip(peer: IpAddr, headers: &HeaderMap) -> IpAddr {
    if !peer.to_canonical().is_loopback() {
        return peer.to_canonical();
    }
    headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.rsplit(',').next())
        .and_then(|value| value.trim().parse::<IpAddr>().ok())
        .unwrap_or(peer)
        .to_canonical()
}

/// One person usually has a whole IPv6 network, so that counts as one address.
fn throttle_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(address) => {
            let part = address.segments();
            IpAddr::V6(Ipv6Addr::new(part[0], part[1], part[2], part[3], 0, 0, 0, 0))
        }
    }
}

impl Auth {
    fn lock_left(&self, ip: IpAddr) -> Option<Duration> {
        let failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        let until = failures.get(&throttle_key(ip))?.locked_until?;
        until.checked_duration_since(Instant::now()).filter(|left| !left.is_zero())
    }

    /// Five free attempts, then a wait that doubles with every further one.
    fn note_failure(&self, ip: IpAddr) {
        let now = Instant::now();
        let mut failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        failures.retain(|_, entry| now.duration_since(entry.last) < 2 * LONGEST_LOCK);
        let entry = failures.entry(throttle_key(ip)).or_insert(Failures { count: 0, last: now, locked_until: None });
        entry.count += 1;
        entry.last = now;
        if entry.count >= FREE_ATTEMPTS {
            let doublings = (entry.count - FREE_ATTEMPTS).min(10);
            entry.locked_until = Some(now + (FIRST_LOCK * 2_u32.pow(doublings)).min(LONGEST_LOCK));
        }
    }

    fn note_success(&self, ip: IpAddr) {
        self.failures.lock().unwrap_or_else(PoisonError::into_inner).remove(&throttle_key(ip));
    }

    async fn verify(&self, password: String, hash: Option<String>) -> bool {
        let Ok(_permit) = self.checks.acquire().await else {
            return false;
        };
        tokio::task::spawn_blocking(move || {
            // Checking against something even for unknown names keeps the
            // response time from giving away which names exist.
            const NOBODY: &str =
                "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHRzb21lc2FsdA$PuTuT5Dtk6c4fGqDPnzbqLKmZFAyKWA1Yl9cvYr0Aq0";
            let known = hash.is_some();
            let hash = hash.unwrap_or_else(|| NOBODY.to_owned());
            let matches = PasswordHash::new(&hash)
                .is_ok_and(|hash| Argon2::default().verify_password(password.as_bytes(), &hash).is_ok());
            matches && known
        })
        .await
        .unwrap_or(false)
    }
}

pub fn check_new_password(password: &str) -> Result<(), &'static str> {
    match password.chars().count() {
        0..10 => Err("Use at least 10 characters for the password."),
        10..=200 => Ok(()),
        _ => Err("That password is too long."),
    }
}

pub async fn hash_password(password: String) -> anyhow::Result<String> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|hash| hash.to_string())
            .map_err(|error| anyhow::anyhow!("can't hash the password: {error}"))
    })
    .await?
}

/// Checks name and password; returns the cookie for the new session.
pub async fn sign_in(
    app: &App,
    ip: IpAddr,
    user_agent: &str,
    username: String,
    password: String,
) -> Result<String, Failure> {
    if let Some(left) = app.auth.lock_left(ip) {
        let minutes = left.as_secs().div_ceil(60);
        let unit = if minutes == 1 { "minute" } else { "minutes" };
        return Err(Failure::too_many(format!("Too many attempts. Try again in {minutes} {unit}.")));
    }
    let admin = app.db.admin(username.trim().to_owned()).await?;
    let hash = admin.as_ref().map(|admin| admin.password_hash.clone());
    let correct = app.auth.verify(password, hash).await;
    let Some(admin) = admin.filter(|_| correct) else {
        app.auth.note_failure(ip);
        warn!(%ip, "failed login");
        return Err(Failure::unauthorized("Wrong username or password."));
    };
    app.auth.note_success(ip);
    let token = random_token(32)?;
    app.db.add_session(sha256_hex(&token), admin.id, ip.to_string(), shorten(user_agent, 200), now()).await?;
    info!(%ip, user = admin.username, "signed in");
    Ok(cookie_text(&token, LONGEST))
}

/// Ends this session; returns a cookie that clears the old one.
pub async fn sign_out(app: &App, admin: Admin, everywhere: bool) -> Result<String, Failure> {
    if everywhere {
        app.db.end_all_sessions(admin.id).await?;
    } else {
        app.db.end_session(admin.session).await?;
    }
    Ok(cookie_text("", 0))
}

/// All sessions end with the old password, including the current one.
pub async fn change_password(app: &App, admin: &Admin, current: String, new: String) -> Result<(), Failure> {
    let row = app.db.admin(admin.username.clone()).await?;
    if !app.auth.verify(current, row.map(|row| row.password_hash)).await {
        return Err(Failure::on_field("current", "That isn't your current password."));
    }
    check_new_password(&new).map_err(|problem| Failure::on_field("password", problem))?;
    app.db.set_admin(admin.username.clone(), hash_password(new).await?, now()).await?;
    info!(user = admin.username, "password changed");
    Ok(())
}

pub async fn prune(app: &App) -> anyhow::Result<()> {
    app.db.prune_sessions(now() - LONGEST, now() - IDLE).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        pairs.iter().map(|(name, value)| (name.parse().unwrap(), value.parse().unwrap())).collect()
    }

    #[test]
    fn finds_the_cookie() {
        let map = headers(&[("cookie", "a=b; __Host-igsave=tok; c=d")]);
        assert_eq!(cookie(&map), Some("tok"));
        assert_eq!(cookie(&headers(&[("cookie", "igsave=x")])), None);
    }

    #[test]
    fn requests_from_other_sites_are_refused() {
        let own = ("x-requested-with", "igsave");
        let host = ("host", "bot.example.com");
        assert!(check_own_page(&headers(&[own, host, ("origin", "https://bot.example.com")])).is_ok());
        assert!(check_own_page(&headers(&[own, host])).is_ok());
        assert!(check_own_page(&headers(&[own, host, ("origin", "https://evil.example.com")])).is_err());
        assert!(check_own_page(&headers(&[own, host, ("origin", "null")])).is_err());
        assert!(check_own_page(&headers(&[host, ("origin", "https://bot.example.com")])).is_err());
    }

    #[test]
    fn believes_only_our_own_proxy() {
        let map = headers(&[("x-forwarded-for", "6.6.6.6, 1.2.3.4")]);
        let ip = |peer: &str| client_ip(peer.parse().unwrap(), &map).to_string();
        assert_eq!(ip("127.0.0.1"), "1.2.3.4");
        assert_eq!(ip("::ffff:127.0.0.1"), "1.2.3.4");
        assert_eq!(ip("9.9.9.9"), "9.9.9.9");
        assert_eq!(client_ip("127.0.0.1".parse().unwrap(), &HeaderMap::new()).to_string(), "127.0.0.1");
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_failures_lock_an_address() {
        let auth = Auth::default();
        let ip: IpAddr = "2001:db8:1:2::3".parse().unwrap();
        let neighbour: IpAddr = "2001:db8:1:2::ffff".parse().unwrap();
        for _ in 0..4 {
            auth.note_failure(ip);
        }
        assert!(auth.lock_left(ip).is_none());
        auth.note_failure(neighbour);
        assert_eq!(auth.lock_left(ip), Some(FIRST_LOCK));
        assert!(auth.lock_left("1.1.1.1".parse().unwrap()).is_none());
        tokio::time::advance(FIRST_LOCK).await;
        assert!(auth.lock_left(ip).is_none());
        auth.note_failure(ip);
        assert_eq!(auth.lock_left(ip), Some(FIRST_LOCK * 2));
        for _ in 0..40 {
            auth.note_failure(ip);
        }
        assert_eq!(auth.lock_left(ip), Some(LONGEST_LOCK));
        auth.note_success(ip);
        assert!(auth.lock_left(ip).is_none());
    }

    #[tokio::test]
    async fn passwords() {
        assert!(check_new_password("short").is_err());
        assert!(check_new_password(&"x".repeat(300)).is_err());
        assert!(check_new_password("long enough").is_ok());
        let hash = hash_password("long enough".into()).await.unwrap();
        assert!(hash.starts_with("$argon2id$"));
        let auth = Auth::default();
        assert!(auth.verify("long enough".into(), Some(hash.clone())).await);
        assert!(!auth.verify("something else".into(), Some(hash)).await);
        assert!(!auth.verify("long enough".into(), None).await);
    }
}
