//! Installs and updates the yt-dlp program.
//!
//! Sites change all the time and yt-dlp follows them, so an old version is the
//! most common reason for failing downloads. A new version is checked against
//! its published checksum and has to start before it replaces the old one.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, bail, ensure};
use serde::Serialize;
use tokio::io::AsyncWriteExt;
use tracing::{info, warn};

use crate::cache::share_with_group;
use crate::process::{self, Args};
use crate::util::{hex, now};

const STABLE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest";
const NIGHTLY: &str = "https://github.com/yt-dlp/yt-dlp-nightly-builds/releases/latest";
/// The build that brings everything along, including the part that lets it look
/// like a real browser.
#[cfg(target_arch = "aarch64")]
const ASSET: &str = "yt-dlp_linux_aarch64";
#[cfg(not(target_arch = "aarch64"))]
const ASSET: &str = "yt-dlp_linux";
const CHECKSUMS: &str = "SHA2-256SUMS";

#[derive(Clone, Debug, Default, Serialize)]
pub struct YtDlpStatus {
    pub version: Option<String>,
    pub updating: bool,
    /// When an update was last tried, and what came of it.
    pub checked_at: Option<i64>,
    pub result: Option<String>,
    pub failed: bool,
}

pub struct YtDlp {
    path: PathBuf,
    http: reqwest::Client,
    status: Mutex<YtDlpStatus>,
    busy: tokio::sync::Mutex<()>,
}

impl YtDlp {
    pub fn new(path: PathBuf) -> anyhow::Result<Self> {
        Ok(Self {
            path,
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(20))
                .timeout(Duration::from_secs(600))
                .user_agent(concat!("igsave/", env!("CARGO_PKG_VERSION")))
                .build()?,
            status: Mutex::default(),
            busy: tokio::sync::Mutex::default(),
        })
    }

    pub fn status(&self) -> YtDlpStatus {
        self.status.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn change(&self, change: impl FnOnce(&mut YtDlpStatus)) {
        change(&mut self.status.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// Reads the installed version; installs the program if it's missing.
    pub async fn prepare(&self, nightly: bool) {
        match version_of(&self.path).await {
            Ok(version) => self.change(|status| status.version = Some(version)),
            Err(error) => {
                warn!(error = format!("{error:#}"), "yt-dlp isn't ready, installing it");
                self.update(nightly).await;
            }
        }
    }

    /// Gets the latest version if there is a newer one.
    pub async fn update(&self, nightly: bool) {
        let Ok(_busy) = self.busy.try_lock() else {
            return;
        };
        self.change(|status| status.updating = true);
        let result = self.fetch_latest(if nightly { NIGHTLY } else { STABLE }).await;
        self.change(|status| {
            status.updating = false;
            status.checked_at = Some(now());
            status.failed = result.is_err();
            match result {
                Ok((version, message)) => {
                    info!(version, "yt-dlp: {message}");
                    status.version = Some(version);
                    status.result = Some(message);
                }
                Err(error) => {
                    warn!(error = format!("{error:#}"), "yt-dlp update failed");
                    status.result = Some(format!("Update failed: {error:#}"));
                }
            }
        });
    }

    async fn fetch_latest(&self, release: &str) -> anyhow::Result<(String, String)> {
        let installed = version_of(&self.path).await.ok();
        let latest = self.latest_version(release).await?;
        if let Some(installed) = installed.as_ref().filter(|installed| **installed == latest) {
            return Ok((installed.clone(), "Already the latest version.".to_owned()));
        }

        let download = |file: &str| format!("{release}/download/{file}");
        let checksums = self.http.get(download(CHECKSUMS)).send().await?.error_for_status()?.text().await?;
        let expected = checksum_for(&checksums, ASSET).context("the release has no checksum for this system")?;

        let fresh = self.path.with_extension("new");
        let result = self.fetch_program(&download(ASSET), &expected, &fresh).await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&fresh).await;
        }
        let version = result?;
        tokio::fs::rename(&fresh, &self.path).await.context("can't replace the program")?;
        let message = match installed {
            Some(old) => format!("Updated from {old} to {version}."),
            None => format!("Installed version {version}."),
        };
        Ok((version, message))
    }

    /// The release page forwards to an address that ends in the version.
    async fn latest_version(&self, release: &str) -> anyhow::Result<String> {
        let page = self.http.head(release).send().await?.error_for_status()?;
        let version = page
            .url()
            .path_segments()
            .and_then(|mut parts| parts.next_back())
            .filter(|version| version.starts_with(|first: char| first.is_ascii_digit()))
            .context("can't tell the latest version")?;
        Ok(version.to_owned())
    }

    async fn fetch_program(&self, address: &str, expected: &str, target: &Path) -> anyhow::Result<String> {
        use sha2::{Digest, Sha256};
        let mut response = self.http.get(address).send().await?.error_for_status()?;
        let mut file = tokio::fs::File::create(target).await.context("can't write the program")?;
        let mut digest = Sha256::new();
        while let Some(chunk) = response.chunk().await? {
            digest.update(&chunk);
            file.write_all(&chunk).await?;
        }
        file.sync_all().await?;
        drop(file);
        let actual = hex(&digest.finalize());
        ensure!(actual == expected, "the download is damaged (checksum mismatch)");
        share_with_group(target, 0o750).await?;
        version_of(target).await.context("the new version doesn't start")
    }
}

async fn version_of(program: &Path) -> anyhow::Result<String> {
    if !program.is_file() {
        bail!("{} doesn't exist", program.display());
    }
    let mut args = Args::new();
    args.add("--ignore-config").add("--version");
    let output = tokio::time::timeout(Duration::from_secs(60), process::run(program, args, |_| {}))
        .await
        .context("it doesn't answer")??;
    let version = output.stdout.trim().to_owned();
    ensure!(output.success && !version.is_empty(), "it can't tell its version");
    Ok(version)
}

fn checksum_for(list: &str, file: &str) -> Option<String> {
    list.lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, name)| name.trim_start().trim_start_matches('*') == file)
        .map(|(sum, _)| sum.to_ascii_lowercase())
        .filter(|sum| sum.len() == 64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_right_checksum() {
        let sum = "A".repeat(64);
        let list = format!("{}  yt-dlp\n{sum}  yt-dlp_linux\n{}  yt-dlp_linux.zip\n", "b".repeat(64), "c".repeat(64));
        assert_eq!(checksum_for(&list, "yt-dlp_linux"), Some("a".repeat(64)));
        assert_eq!(checksum_for(&list, "yt-dlp_macos"), None);
        assert_eq!(checksum_for("short  yt-dlp_linux", "yt-dlp_linux"), None);
        assert_eq!(hex(&[0, 255, 16]), "00ff10");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reads_the_version() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yt-dlp");
        assert!(version_of(&path).await.is_err());
        std::fs::write(&path, "#!/bin/sh\necho 2026.12.12\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(version_of(&path).await.unwrap(), "2026.12.12");
        let ytdlp = YtDlp::new(path).unwrap();
        ytdlp.prepare(false).await;
        assert_eq!(ytdlp.status().version.as_deref(), Some("2026.12.12"));
    }
}
