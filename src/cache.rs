//! Downloaded files on disk.
//!
//! Every download has a directory named after its key. The `files` table says
//! what is in it and how long it stays; a directory without a row is the rest
//! of an interrupted download and gets removed.
//!
//! Each key has a lock. Whoever downloads or deletes holds it alone; whoever
//! sends or serves the files shares it. So two people asking for the same link
//! cause one download, and nothing is deleted while it's being sent.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use tokio::sync::RwLock;
use tracing::{info, warn};

use crate::store::{Db, DbResult, FileEntry};
use crate::util::{human_bytes, sha256_hex};

pub struct Cache {
    root: PathBuf,
    db: Db,
    locks: Mutex<HashMap<String, Weak<RwLock<()>>>>,
}

/// Same link and same quality, same files. Links that differ only in tracking
/// parameters count as different.
pub fn key_for(url: &str, quality: &str) -> String {
    sha256_hex(format!("{url}|{quality}"))
}

impl Cache {
    pub fn new(root: PathBuf, db: Db) -> Self {
        Self { root, db, locks: Mutex::default() }
    }

    pub fn lock(&self, key: &str) -> Arc<RwLock<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(lock) = locks.get(key).and_then(Weak::upgrade) {
            return lock;
        }
        locks.retain(|_, lock| lock.strong_count() > 0);
        let lock = Arc::new(RwLock::new(()));
        locks.insert(key.to_owned(), Arc::downgrade(&lock));
        lock
    }

    pub fn dir(&self, key: &str) -> PathBuf {
        self.root.join(key)
    }

    /// Finds a finished download that hasn't expired. Hold the key's lock.
    pub async fn lookup(&self, key: &str, now: i64) -> DbResult<Option<FileEntry>> {
        let Some(entry) = self.db.file(key.to_owned()).await? else {
            return Ok(None);
        };
        let dir = self.dir(key);
        let complete = !entry.items.is_empty() && entry.items.iter().all(|item| dir.join(&item.file).is_file());
        Ok((complete && entry.expires_at > now).then_some(entry))
    }

    /// Makes an empty directory for a new download. Hold the key's lock alone.
    pub async fn prepare(&self, key: &str) -> anyhow::Result<PathBuf> {
        self.remove(key).await?;
        let dir = self.dir(key);
        tokio::fs::create_dir_all(&dir).await?;
        share_with_group(&dir, 0o2750).await?;
        Ok(dir)
    }

    /// Deletes a download and everything that remembers it. Hold the key's
    /// lock alone.
    pub async fn remove(&self, key: &str) -> anyhow::Result<()> {
        self.db.forget_file(key.to_owned()).await?;
        match tokio::fs::remove_dir_all(self.dir(key)).await {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// Like [`Cache::remove`], but leaves downloads alone that are in use.
    pub async fn remove_if_idle(&self, key: &str) -> bool {
        let lock = self.lock(key);
        let Ok(_alone) = lock.try_write() else {
            return false;
        };
        match self.remove(key).await {
            Ok(()) => true,
            Err(error) => {
                warn!(key, %error, "couldn't delete a download");
                false
            }
        }
    }

    /// Deletes everything that has expired and the rests of interrupted
    /// downloads.
    pub async fn sweep(&self, now: i64) -> anyhow::Result<()> {
        let mut known = Vec::new();
        for entry in self.db.files().await? {
            if entry.expires_at <= now {
                self.remove_if_idle(&entry.key).await;
            } else {
                known.push(entry.key);
            }
        }
        let mut dirs = tokio::fs::read_dir(&self.root).await?;
        while let Some(dir) = dirs.next_entry().await? {
            let name = dir.file_name().to_string_lossy().into_owned();
            if !known.contains(&name) && self.db.file(name.clone()).await?.is_none() {
                self.remove_if_idle(&name).await;
            }
        }
        Ok(())
    }

    /// Deletes the oldest downloads until the rest fits into `limit` bytes.
    pub async fn enforce_limit(&self, limit: u64) -> anyhow::Result<()> {
        let entries = self.db.files().await?;
        let mut total: u64 = entries.iter().map(|entry| entry.bytes).sum();
        for entry in entries {
            if total <= limit {
                break;
            }
            if self.remove_if_idle(&entry.key).await {
                total -= entry.bytes;
                info!(url = entry.url, size = human_bytes(entry.bytes), "deleted early to stay within the disk limit");
            }
        }
        Ok(())
    }

    /// Free space on the disk that holds the downloads.
    pub fn free_space(&self) -> u64 {
        disk_space(&self.root).map_or(u64::MAX, |(free, _)| free)
    }

    /// Free and total space of that disk.
    pub fn disk(&self) -> Option<(u64, u64)> {
        disk_space(&self.root)
    }
}

#[cfg(unix)]
fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let info = nix::sys::statvfs::statvfs(path).ok()?;
    #[allow(
        clippy::unnecessary_cast,
        clippy::cast_lossless,
        reason = "the width of these types differs between systems"
    )]
    let (block, free, total) = (info.fragment_size() as u64, info.blocks_available() as u64, info.blocks() as u64);
    Some((block.saturating_mul(free), block.saturating_mul(total)))
}

#[cfg(not(unix))]
fn disk_space(_: &Path) -> Option<(u64, u64)> {
    None
}

/// The Bot API server runs as another user in our group and reads files here.
#[cfg(unix)]
pub async fn share_with_group(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).await
}

#[cfg(not(unix))]
pub async fn share_with_group(_: &Path, _: u32) -> std::io::Result<()> {
    Ok(())
}

/// Size of everything in a directory, including unfinished pieces.
pub async fn dir_size(dir: &Path) -> u64 {
    let mut total = 0;
    if let Ok(mut entries) = tokio::fs::read_dir(dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            total += entry.metadata().await.map_or(0, |info| info.len());
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::media::MediaKind;
    use crate::store::FileItem;

    struct Setup {
        cache: Cache,
        _dir: tempfile::TempDir,
    }

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        Setup { cache: Cache::new(dir.path().to_owned(), Db::in_memory()), _dir: dir }
    }

    impl Setup {
        async fn put(&self, key: &str, size: usize, created_at: i64, expires_at: i64) {
            let dir = self.cache.prepare(key).await.unwrap();
            std::fs::write(dir.join("a.mp4"), vec![0; size]).unwrap();
            let item = FileItem {
                file: "a.mp4".into(),
                name: "A.mp4".into(),
                kind: MediaKind::Video,
                bytes: size as u64,
                title: None,
                performer: None,
                duration: None,
                width: None,
                height: None,
                thumb: None,
                caption: None,
            };
            let entry = FileEntry {
                key: key.into(),
                url: String::new(),
                provider: "x".into(),
                title: None,
                items: vec![item],
                bytes: size as u64,
                created_at,
                expires_at,
            };
            self.cache.db.save_file(entry).await.unwrap();
        }

        async fn has(&self, key: &str, now: i64) -> bool {
            self.cache.lookup(key, now).await.unwrap().is_some()
        }
    }

    #[test]
    fn keys_depend_on_link_and_quality() {
        assert_eq!(key_for("https://x.com/a", "").len(), 64);
        assert_ne!(key_for("https://x.com/a", ""), key_for("https://x.com/a", "profile"));
        assert_eq!(key_for("https://x.com/a", ""), sha256_hex("https://x.com/a|"));
    }

    #[tokio::test]
    async fn miss_then_hit_then_expiry() {
        let setup = setup();
        assert!(!setup.has("k", 5).await);
        setup.put("k", 4, 1, 10).await;
        assert!(setup.has("k", 9).await);
        assert!(!setup.has("k", 10).await);
        std::fs::remove_file(setup.cache.dir("k").join("a.mp4")).unwrap();
        assert!(!setup.has("k", 9).await, "a missing file is no hit");
    }

    #[tokio::test]
    async fn sweep_removes_expired_and_unfinished_downloads() {
        let setup = setup();
        setup.put("old", 4, 1, 10).await;
        setup.put("new", 4, 1, 20).await;
        let partial = setup.cache.prepare("partial").await.unwrap();
        std::fs::write(partial.join("clip.mp4.part"), "x").unwrap();
        setup.put("busy", 4, 1, 10).await;
        let lock = setup.cache.lock("busy");
        let sending = lock.read().await;
        setup.cache.sweep(10).await.unwrap();
        assert!(!setup.cache.dir("old").exists());
        assert!(!partial.exists());
        assert!(setup.has("new", 10).await);
        assert!(setup.cache.dir("busy").exists(), "deleted while it was being sent");
        drop(sending);
        setup.cache.sweep(10).await.unwrap();
        assert!(!setup.cache.dir("busy").exists());
    }

    #[tokio::test]
    async fn limit_deletes_the_oldest_first() {
        let setup = setup();
        setup.put("old", 5, 1, 100).await;
        setup.put("new", 5, 2, 100).await;
        setup.cache.enforce_limit(10).await.unwrap();
        assert!(setup.has("old", 5).await);
        setup.put("newest", 5, 3, 100).await;
        setup.cache.enforce_limit(10).await.unwrap();
        assert!(!setup.has("old", 5).await);
        assert!(setup.has("new", 5).await && setup.has("newest", 5).await);
    }

    #[tokio::test]
    async fn the_same_key_waits_for_its_turn() {
        let setup = setup();
        let first = setup.cache.lock("k").write_owned().await;
        let second = setup.cache.lock("k");
        assert!(tokio::time::timeout(Duration::from_millis(30), second.write()).await.is_err());
        assert!(setup.cache.lock("other").try_write().is_ok());
        drop(first);
        assert!(second.try_write().is_ok());
    }

    #[tokio::test]
    async fn forgotten_locks_are_cleaned_up() {
        let setup = setup();
        for number in 0..50 {
            drop(setup.cache.lock(&number.to_string()));
        }
        assert!(setup.cache.locks.lock().unwrap().len() <= 1);
        assert!(setup.cache.free_space() > 0);
    }
}
