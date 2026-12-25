//! Settings an admin can change while the bot runs.
//!
//! They are stored as one JSON document in the database and published through a
//! watch channel, so every part of the program always sees the latest version.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::watch;

use crate::config::Config;
use crate::store::{Db, DbResult};

const KEY: &str = "settings";
const BOT_TOKEN_KEY: &str = "bot_token";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Only members of a channel may use the bot.
    pub gate_enabled: bool,
    pub gate_channel: Option<i64>,
    pub gate_invite_link: String,
    /// First part of the /start reply; the channel hint is added by itself.
    pub start_message: String,

    pub workers: u32,
    pub queue_limit: u32,
    pub job_timeout_minutes: u32,
    pub rate_limit_count: u32,
    pub rate_limit_minutes: u32,

    /// How long a direct link works and its file stays on disk.
    pub link_minutes: u32,
    /// Bigger files get only a direct link.
    pub telegram_max_mb: u32,
    pub max_file_mb: u32,
    pub cache_max_mb: u32,
    pub min_free_mb: u32,

    pub disabled_sites: Vec<String>,
    /// Sites that refuse this server's address can be reached another way.
    pub site_proxies: BTreeMap<String, String>,
    pub ytdlp_auto_update: bool,
    pub ytdlp_nightly: bool,

    pub broadcast_per_second: u32,
    pub history_days: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            gate_enabled: false,
            gate_channel: None,
            gate_invite_link: String::new(),
            start_message: "👋 Send an Instagram, X (Twitter), TikTok, YouTube, Facebook, Pinterest, SoundCloud, Spotify, or Reddit link to download it."
                .to_owned(),
            workers: 3,
            queue_limit: 50,
            job_timeout_minutes: 60,
            rate_limit_count: 30,
            rate_limit_minutes: 10,
            link_minutes: 120,
            telegram_max_mb: 2000,
            max_file_mb: 8 * 1024,
            cache_max_mb: 30 * 1024,
            min_free_mb: 5 * 1024,
            disabled_sites: Vec::new(),
            site_proxies: BTreeMap::new(),
            ytdlp_auto_update: true,
            ytdlp_nightly: false,
            broadcast_per_second: 20,
            history_days: 90,
        }
    }
}

/// A rejected change: which field, and why, in words for the admin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FieldError {
    pub field: String,
    pub message: String,
}

impl Settings {
    /// Applies a partial JSON object on top of these settings.
    pub fn merged(&self, changes: Map<String, Value>) -> Result<Self, FieldError> {
        let mut document = match serde_json::to_value(self) {
            Ok(Value::Object(document)) => document,
            _ => Map::new(),
        };
        for (field, value) in changes {
            if !document.contains_key(&field) {
                return Err(FieldError { message: "There is no such setting.".to_owned(), field });
            }
            document.insert(field.clone(), value);
            // One field at a time, so the message can name the right one.
            if serde_json::from_value::<Self>(Value::Object(document.clone())).is_err() {
                return Err(FieldError { message: "That isn't a valid value.".to_owned(), field });
            }
        }
        let mut next: Self = serde_json::from_value(Value::Object(document))
            .map_err(|_| FieldError { field: String::new(), message: "Those settings aren't valid.".to_owned() })?;
        next.gate_invite_link = full_invite_link(&next.gate_invite_link);
        next.start_message = next.start_message.trim().to_owned();
        next.disabled_sites.sort();
        next.disabled_sites.dedup();
        next.site_proxies.retain(|_, address| {
            *address = address.trim().to_owned();
            !address.is_empty()
        });
        next.check()?;
        Ok(next)
    }

    fn check(&self) -> Result<(), FieldError> {
        let fail = |field: &str, message: String| Err(FieldError { field: field.to_owned(), message });
        let ranges = [
            ("workers", self.workers, 1, 8),
            ("queue_limit", self.queue_limit, 1, 1000),
            ("job_timeout_minutes", self.job_timeout_minutes, 1, 720),
            ("rate_limit_count", self.rate_limit_count, 1, 10_000),
            ("rate_limit_minutes", self.rate_limit_minutes, 1, 1440),
            ("link_minutes", self.link_minutes, 1, 7 * 1440),
            ("telegram_max_mb", self.telegram_max_mb, 1, 2000),
            ("max_file_mb", self.max_file_mb, 1, 200 * 1024),
            ("cache_max_mb", self.cache_max_mb, 100, 10_000 * 1024),
            ("min_free_mb", self.min_free_mb, 500, 10_000 * 1024),
            ("broadcast_per_second", self.broadcast_per_second, 1, 30),
            ("history_days", self.history_days, 1, 3650),
        ];
        for (field, value, low, high) in ranges {
            if !(low..=high).contains(&value) {
                return fail(field, format!("Choose a number from {low} to {high}."));
            }
        }
        if self.gate_enabled {
            if self.gate_channel.is_none() {
                return fail("gate_channel", "Enter the numeric id of the channel, for example -1001234567890.".into());
            }
            if !self.gate_invite_link.starts_with("https://t.me/") {
                return fail("gate_invite_link", "Enter the invite link, starting with https://t.me/.".into());
            }
        }
        for address in self.site_proxies.values() {
            let known = ["http://", "https://", "socks5://", "socks5h://"];
            if !known.iter().any(|scheme| address.starts_with(scheme)) || url::Url::parse(address).is_err() {
                return fail("site_proxies", "A proxy address looks like socks5h://user:password@host:1080.".into());
            }
        }
        if self.start_message.is_empty() {
            return fail("start_message", "Write what people see when they start the bot.".into());
        }
        if self.start_message.chars().count() > 3000 {
            return fail("start_message", "Keep it under 3000 characters.".into());
        }
        Ok(())
    }

    pub fn site_enabled(&self, name: &str) -> bool {
        !self.disabled_sites.iter().any(|site| site == name)
    }

    pub fn proxy_for(&self, site: &str) -> Option<&str> {
        self.site_proxies.get(site).map(String::as_str)
    }

    pub fn link_seconds(&self) -> i64 {
        i64::from(self.link_minutes) * 60
    }
}

pub const fn megabytes(count: u32) -> u64 {
    (count as u64) << 20
}

#[derive(Clone)]
pub struct SettingsStore {
    db: Db,
    current: Arc<watch::Sender<Arc<Settings>>>,
}

/// People often copy the link as "t.me/channel"; buttons need all of it.
fn full_invite_link(link: &str) -> String {
    let link = link.trim();
    let bare = link.strip_prefix("https://").or_else(|| link.strip_prefix("http://")).unwrap_or(link);
    if bare.starts_with("t.me/") { format!("https://{bare}") } else { link.to_owned() }
}

impl SettingsStore {
    /// Loads the saved settings; on the very first run the channel comes from
    /// the environment.
    pub async fn load(db: Db, config: &Config) -> anyhow::Result<Self> {
        let settings = if let Some(text) = db.kv_get(KEY).await? {
            serde_json::from_str(&text)?
        } else {
            let first = Settings {
                gate_enabled: config.gate_channel.is_some() && config.gate_invite_link.is_some(),
                gate_channel: config.gate_channel,
                gate_invite_link: full_invite_link(config.gate_invite_link.as_deref().unwrap_or_default()),
                ..Settings::default()
            };
            db.kv_set(KEY, serde_json::to_string(&first)?).await?;
            first
        };
        Ok(Self { db, current: Arc::new(watch::Sender::new(Arc::new(settings))) })
    }

    pub fn get(&self) -> Arc<Settings> {
        self.current.borrow().clone()
    }

    /// Wakes up whenever the settings change.
    pub fn subscribe(&self) -> watch::Receiver<Arc<Settings>> {
        self.current.subscribe()
    }

    pub async fn save(&self, next: Settings) -> anyhow::Result<Arc<Settings>> {
        self.db.kv_set(KEY, serde_json::to_string(&next)?).await?;
        let next = Arc::new(next);
        self.current.send_replace(next.clone());
        Ok(next)
    }

    /// The token set in the dashboard wins over the one from the environment.
    pub async fn bot_token(&self, config: &Config) -> DbResult<Option<String>> {
        Ok(self.db.kv_get(BOT_TOKEN_KEY).await?.or_else(|| config.bot_token.clone()))
    }

    pub async fn save_bot_token(&self, token: &str) -> DbResult<()> {
        self.db.kv_set(BOT_TOKEN_KEY, token.to_owned()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changes(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(map) => map,
            _ => panic!("not an object"),
        }
    }

    #[test]
    fn defaults_are_valid() {
        assert_eq!(Settings::default().check(), Ok(()));
    }

    #[test]
    fn merges_partial_changes() {
        let next = Settings::default()
            .merged(changes(serde_json::json!({"workers": 4, "disabled_sites": ["x", "tiktok", "x"]})))
            .unwrap();
        assert_eq!(next.workers, 4);
        assert_eq!(next.link_minutes, 120);
        assert_eq!(next.disabled_sites, ["tiktok", "x"]);
        let next = next
            .merged(changes(serde_json::json!({"site_proxies": {"youtube": " socks5h://127.0.0.1:1080 ", "x": ""}})))
            .unwrap();
        assert_eq!(next.proxy_for("youtube"), Some("socks5h://127.0.0.1:1080"));
        assert_eq!(next.proxy_for("x"), None);
        assert!(!next.site_enabled("x"));
        assert!(next.site_enabled("youtube"));
    }

    #[test]
    fn names_the_field_that_is_wrong() {
        let error = |value| Settings::default().merged(changes(value)).unwrap_err().field;
        assert_eq!(error(serde_json::json!({"workers": 0})), "workers");
        assert_eq!(error(serde_json::json!({"workers": "many"})), "workers");
        assert_eq!(error(serde_json::json!({"telegram_max_mb": 5000})), "telegram_max_mb");
        assert_eq!(error(serde_json::json!({"nope": 1})), "nope");
        assert_eq!(error(serde_json::json!({"gate_enabled": true})), "gate_channel");
        assert_eq!(
            error(serde_json::json!({"gate_enabled": true, "gate_channel": -100, "gate_invite_link": "x"})),
            "gate_invite_link"
        );
        assert_eq!(error(serde_json::json!({"start_message": "  "})), "start_message");
        assert_eq!(error(serde_json::json!({"site_proxies": {"youtube": "1.2.3.4:1080"}})), "site_proxies");
    }

    #[test]
    fn completes_the_invite_link() {
        for link in ["t.me/channel", " http://t.me/channel ", "https://t.me/channel"] {
            assert_eq!(full_invite_link(link), "https://t.me/channel");
        }
        assert_eq!(full_invite_link("example.com/t.me/x"), "example.com/t.me/x");
        assert_eq!(full_invite_link(""), "");
    }

    #[test]
    fn unknown_stored_fields_do_not_break_loading() {
        let settings: Settings = serde_json::from_str(r#"{"workers": 3, "from_the_future": true}"#).unwrap();
        assert_eq!(settings.workers, 3);
        assert_eq!(settings.history_days, 90);
    }
}
