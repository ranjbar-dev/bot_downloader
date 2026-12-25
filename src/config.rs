//! Start-up configuration from the environment.
//!
//! Only what the program needs before it can open its database lives here.
//! Everything an admin may want to change later is in [`crate::settings`].

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use url::Url;

/// Where the systemd unit and the command line look for the settings by default.
pub const DEFAULT_ENV_FILE: &str = "/etc/igsave/igsave.env";

const DEFAULT_DATA_DIR: &str = "/var/lib/igsave";
const DEFAULT_LISTEN: &str = "127.0.0.1:8090";
const PUBLIC_BOT_API: &str = "https://api.telegram.org";

#[derive(Clone, Debug)]
pub struct Config {
    pub data_dir: PathBuf,
    pub listen: SocketAddr,
    /// Base of the links users get, without a trailing slash.
    pub public_url: String,
    pub bot_api_url: String,
    /// First-run values; the database takes over once it has its own.
    pub bot_token: Option<String>,
    pub gate_channel: Option<i64>,
    pub gate_invite_link: Option<String>,
    /// Asked for another exit address when a site refuses the proxy's current one.
    pub proxy_renew_url: Option<String>,
    /// Overrides for tests and unusual installations.
    pub ytdlp_path: Option<PathBuf>,
    pub web_dir: Option<PathBuf>,
}

impl Config {
    /// Reads the process environment. If DATA_DIR isn't there, falls back to
    /// the environment file, so commands work outside systemd too.
    pub fn load(env_file: Option<&Path>) -> anyhow::Result<Self> {
        let from_file = match env_file {
            Some(path) => read_env_file(path)?,
            None if std::env::var_os("DATA_DIR").is_none() && Path::new(DEFAULT_ENV_FILE).exists() => {
                read_env_file(Path::new(DEFAULT_ENV_FILE))?
            }
            None => HashMap::new(),
        };
        Self::from_lookup(|key| std::env::var(key).ok().or_else(|| from_file.get(key).cloned()))
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let get = |key: &str| lookup(key).map(|value| value.trim().to_owned()).filter(|value| !value.is_empty());
        let listen: SocketAddr = get("LISTEN")
            .unwrap_or_else(|| DEFAULT_LISTEN.to_owned())
            .parse()
            .context("LISTEN must be an address and port, for example 127.0.0.1:8090")?;
        let public_url = match get("PUBLIC_URL") {
            Some(value) => base_url("PUBLIC_URL", &value)?,
            None => format!("http://{listen}"),
        };
        let bot_api_url = base_url("BOT_API_URL", &get("BOT_API_URL").unwrap_or_else(|| PUBLIC_BOT_API.to_owned()))?;
        let gate_channel = get("GATE_CHANNEL")
            .map(|value| value.parse::<i64>())
            .transpose()
            .context("GATE_CHANNEL must be a numeric channel id, for example -1001234567890")?;
        Ok(Self {
            data_dir: PathBuf::from(get("DATA_DIR").unwrap_or_else(|| DEFAULT_DATA_DIR.to_owned())),
            listen,
            public_url,
            bot_api_url,
            bot_token: get("BOT_TOKEN"),
            gate_channel,
            gate_invite_link: get("GATE_INVITE_LINK"),
            proxy_renew_url: get("PROXY_RENEW_URL"),
            ytdlp_path: get("YTDLP_PATH").map(PathBuf::from),
            web_dir: get("WEB_DIR").map(PathBuf::from),
        })
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("igsave.db")
    }

    /// Downloads. The Bot API server reads files from here by path.
    pub fn cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache")
    }

    /// One cookies.txt per site.
    pub fn cookies_dir(&self) -> PathBuf {
        self.data_dir.join("cookies")
    }

    /// Scratch space of running downloads.
    pub fn work_dir(&self) -> PathBuf {
        self.data_dir.join("work")
    }

    pub fn ytdlp(&self) -> PathBuf {
        self.ytdlp_path.clone().unwrap_or_else(|| self.data_dir.join("bin").join("yt-dlp"))
    }

    /// With our own Bot API server, files are handed over as paths and may be
    /// up to 2000 MB. The public one needs uploads and stops at 50 MB.
    pub fn bot_api_is_local(&self) -> bool {
        self.bot_api_url != PUBLIC_BOT_API
    }
}

fn base_url(name: &str, value: &str) -> anyhow::Result<String> {
    let url = Url::parse(value).with_context(|| format!("{name} isn't a valid address"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        bail!("{name} must start with http:// or https://");
    }
    Ok(value.trim_end_matches('/').to_owned())
}

/// The subset of systemd's EnvironmentFile format that this project writes:
/// KEY=value lines, comments, optional quotes.
fn read_env_file(path: &Path) -> anyhow::Result<HashMap<String, String>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("can't read {}", path.display()))?;
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| {
            let value = value.trim();
            let unquoted =
                ['"', '\''].iter().find_map(|quote| value.strip_prefix(*quote)?.strip_suffix(*quote)).unwrap_or(value);
            (key.trim().to_owned(), unquoted.to_owned())
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(pairs: &[(&str, &str)]) -> anyhow::Result<Config> {
        let map: HashMap<_, _> = pairs.iter().copied().collect();
        Config::from_lookup(|key| map.get(key).map(|value| (*value).to_owned()))
    }

    #[test]
    fn defaults_match_the_service_layout() {
        let config = config(&[]).unwrap();
        assert_eq!(config.db_path(), Path::new("/var/lib/igsave/igsave.db"));
        assert_eq!(config.ytdlp(), Path::new("/var/lib/igsave/bin/yt-dlp"));
        assert_eq!(config.listen.to_string(), "127.0.0.1:8090");
        assert!(!config.bot_api_is_local());
    }

    #[test]
    fn reads_values_and_trims_slashes() {
        let config = config(&[
            ("PUBLIC_URL", "https://bot.example.com/"),
            ("BOT_API_URL", "http://127.0.0.1:8081"),
            ("GATE_CHANNEL", "-1001234567890"),
            ("BOT_TOKEN", " 123:abc "),
        ])
        .unwrap();
        assert_eq!(config.public_url, "https://bot.example.com");
        assert!(config.bot_api_is_local());
        assert_eq!(config.gate_channel, Some(-1_001_234_567_890));
        assert_eq!(config.bot_token.as_deref(), Some("123:abc"));
    }

    #[test]
    fn rejects_nonsense() {
        assert!(config(&[("GATE_CHANNEL", "@channel")]).is_err());
        assert!(config(&[("PUBLIC_URL", "bot.example.com")]).is_err());
        assert!(config(&[("LISTEN", "8090")]).is_err());
    }

    #[test]
    fn env_file_format() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("igsave.env");
        std::fs::write(&path, "# note\nDATA_DIR=/tmp/x\nBOT_TOKEN=\"1:a=b\"\n\nLISTEN='127.0.0.1:1'\n").unwrap();
        let values = read_env_file(&path).unwrap();
        assert_eq!(values["DATA_DIR"], "/tmp/x");
        assert_eq!(values["BOT_TOKEN"], "1:a=b");
        assert_eq!(values["LISTEN"], "127.0.0.1:1");
    }
}
