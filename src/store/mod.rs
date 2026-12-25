//! SQLite storage.
//!
//! One connection behind a mutex is plenty for a bot like this and rules out
//! "database is locked" errors. Queries run on the blocking thread pool, so a
//! slow disk never stalls the async side. Each table has its own file with the
//! functions that touch it; no other module writes SQL.

mod admins;
mod broadcasts;
mod files;
mod jobs;
mod links;
mod members;
mod stats;
mod users;

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::{Connection, OptionalExtension, params};

pub use admins::{AdminRow, SessionRow};
pub use broadcasts::{BroadcastRow, BroadcastState};
pub use files::{FileEntry, FileItem};
pub use jobs::{JobFilter, JobRow, JobSource, JobState, NewJob, Outcome};
pub use links::{LinkRow, NewLink};
pub use stats::{DayCount, NameCount, Totals};
pub use users::{Person, UserFilter, UserRow};

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("database: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("stored data can't be read: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the program is shutting down")]
    Closed,
}

pub type DbResult<T> = Result<T, DbError>;

/// Each entry upgrades the schema by one version; never edit an old one.
const MIGRATIONS: &[&str] = &[r"
CREATE TABLE kv (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;

-- Who is in the gate channel. Kept current by Telegram's chat_member events.
CREATE TABLE members (
    user_id    INTEGER PRIMARY KEY,
    status     TEXT    NOT NULL,
    updated_at INTEGER NOT NULL
);

-- Everyone who has written to the bot.
CREATE TABLE users (
    user_id     INTEGER PRIMARY KEY,
    username    TEXT,
    name        TEXT    NOT NULL DEFAULT '',
    language    TEXT,
    first_seen  INTEGER NOT NULL,
    last_seen   INTEGER NOT NULL,
    banned_at   INTEGER,
    ban_reason  TEXT,
    unreachable INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX users_last_seen ON users (last_seen);

CREATE TABLE jobs (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    source            TEXT    NOT NULL,
    state             TEXT    NOT NULL,
    user_id           INTEGER,
    chat_id           INTEGER,
    message_id        INTEGER,
    status_message_id INTEGER,
    url               TEXT    NOT NULL,
    provider          TEXT    NOT NULL,
    quality           TEXT    NOT NULL DEFAULT '',
    file_key          TEXT    NOT NULL,
    attempts          INTEGER NOT NULL DEFAULT 0,
    delivered         INTEGER NOT NULL DEFAULT 0,
    from_disk         INTEGER NOT NULL DEFAULT 0,
    title             TEXT,
    file_count        INTEGER NOT NULL DEFAULT 0,
    bytes             INTEGER NOT NULL DEFAULT 0,
    error_kind        TEXT,
    error_detail      TEXT,
    created_at        INTEGER NOT NULL,
    started_at        INTEGER,
    finished_at       INTEGER,
    -- Telegram repeats updates it isn't sure we got; one message must not
    -- turn into two downloads.
    UNIQUE (chat_id, message_id, url)
);
CREATE INDEX jobs_state   ON jobs (state, id);
CREATE INDEX jobs_user    ON jobs (user_id, id);
CREATE INDEX jobs_created ON jobs (created_at);

-- Finished downloads that are still on disk, one row per cache directory.
CREATE TABLE files (
    key        TEXT PRIMARY KEY,
    url        TEXT    NOT NULL,
    provider   TEXT    NOT NULL,
    title      TEXT,
    items      TEXT    NOT NULL,
    bytes      INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE links (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    token       TEXT    NOT NULL UNIQUE,
    job_id      INTEGER REFERENCES jobs (id) ON DELETE CASCADE,
    file_key    TEXT    NOT NULL,
    file        TEXT    NOT NULL,
    name        TEXT    NOT NULL,
    bytes       INTEGER NOT NULL,
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL,
    revoked_at  INTEGER,
    hits        INTEGER NOT NULL DEFAULT 0,
    sent_bytes  INTEGER NOT NULL DEFAULT 0,
    last_hit_at INTEGER
);
CREATE INDEX links_file ON links (file_key);
CREATE INDEX links_job  ON links (job_id);

CREATE TABLE broadcasts (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    text         TEXT    NOT NULL,
    html         INTEGER NOT NULL,
    state        TEXT    NOT NULL,
    total        INTEGER NOT NULL,
    sent         INTEGER NOT NULL DEFAULT 0,
    failed       INTEGER NOT NULL DEFAULT 0,
    last_user_id INTEGER NOT NULL DEFAULT 0,
    created_at   INTEGER NOT NULL,
    finished_at  INTEGER
);

CREATE TABLE admins (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    username      TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    password_hash TEXT    NOT NULL,
    updated_at    INTEGER NOT NULL
);

-- Only a hash of each session token is stored, so a leaked database backup
-- can't be used to sign in.
CREATE TABLE sessions (
    token_hash TEXT PRIMARY KEY,
    admin_id   INTEGER NOT NULL REFERENCES admins (id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL,
    last_seen  INTEGER NOT NULL,
    ip         TEXT    NOT NULL,
    user_agent TEXT    NOT NULL
) WITHOUT ROWID;
"];

#[derive(Clone)]
pub struct Db {
    connection: Arc<Mutex<Connection>>,
}

impl Db {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        if !path.exists() {
            // The file holds the bot token, so nobody else may read it. SQLite
            // gives its -wal and -shm files the same permissions.
            create_private(path)?;
        }
        let connection = Connection::open(path)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        Self::prepare(connection)
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::prepare(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn prepare(mut connection: Connection) -> anyhow::Result<Self> {
        connection.busy_timeout(std::time::Duration::from_secs(10))?;
        connection.pragma_update(None, "foreign_keys", true)?;
        migrate(&mut connection)?;
        Ok(Self { connection: Arc::new(Mutex::new(connection)) })
    }

    /// Runs `work` with the connection on a blocking thread.
    pub(crate) async fn run<T, F>(&self, work: F) -> DbResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> DbResult<T> + Send + 'static,
    {
        let connection = Arc::clone(&self.connection);
        tokio::task::spawn_blocking(move || {
            let mut connection = connection.lock().unwrap_or_else(PoisonError::into_inner);
            work(&mut connection)
        })
        .await
        .map_err(|_| DbError::Closed)?
    }

    pub async fn kv_get(&self, key: &'static str) -> DbResult<Option<String>> {
        self.run(move |db| {
            Ok(db
                .prepare_cached("SELECT value FROM kv WHERE key = ?")?
                .query_row([key], |row| row.get(0))
                .optional()?)
        })
        .await
    }

    pub async fn kv_set(&self, key: &'static str, value: String) -> DbResult<()> {
        self.run(move |db| {
            db.execute(
                "INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = ?2",
                params![key, value],
            )?;
            Ok(())
        })
        .await
    }

    /// Fails if the database can't answer; used by the health check.
    pub async fn ping(&self) -> DbResult<()> {
        self.run(|db| Ok(db.query_row("SELECT 1", [], |_| Ok(()))?)).await
    }

    /// Removes finished jobs, their links and old broadcasts from the history.
    pub async fn prune_history(&self, before: i64) -> DbResult<usize> {
        self.run(move |db| {
            let jobs = db.execute(
                "DELETE FROM jobs WHERE state IN ('done', 'failed', 'cancelled') AND finished_at < ?1
                   AND NOT EXISTS (SELECT 1 FROM links l WHERE l.job_id = jobs.id AND l.expires_at > ?1)",
                [before],
            )?;
            db.execute("DELETE FROM broadcasts WHERE finished_at < ?", [before])?;
            Ok(jobs)
        })
        .await
    }
}

#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(path).map(drop)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> std::io::Result<()> {
    std::fs::File::create_new(path).map(drop)
}

fn migrate(connection: &mut Connection) -> anyhow::Result<()> {
    let version: usize = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    anyhow::ensure!(
        version <= MIGRATIONS.len(),
        "the database was written by a newer version of igsave (schema {version})"
    );
    for (index, script) in MIGRATIONS.iter().enumerate().skip(version) {
        let change = connection.transaction()?;
        change.execute_batch(script)?;
        change.pragma_update(None, "user_version", index + 1)?;
        change.commit()?;
    }
    Ok(())
}

/// Turns what someone typed into a LIKE pattern that matches it literally.
fn like_pattern(search: &str) -> String {
    let mut pattern = String::with_capacity(search.len() + 2);
    pattern.push('%');
    for letter in search.chars() {
        if matches!(letter, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(letter);
    }
    pattern.push('%');
    pattern
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn opens_twice_and_keeps_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let db = Db::open(&path).unwrap();
        db.kv_set("a", "1".into()).await.unwrap();
        db.kv_set("a", "2".into()).await.unwrap();
        drop(db);
        let db = Db::open(&path).unwrap();
        assert_eq!(db.kv_get("a").await.unwrap().as_deref(), Some("2"));
        assert_eq!(db.kv_get("b").await.unwrap(), None);
        db.ping().await.unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for name in ["test.db", "test.db-wal"] {
                let mode = std::fs::metadata(dir.path().join(name)).unwrap().permissions().mode();
                assert_eq!(mode & 0o077, 0, "{name} is readable by others");
            }
        }
    }

    #[test]
    fn refuses_a_newer_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        Connection::open(&path).unwrap().pragma_update(None, "user_version", 99).unwrap();
        assert!(Db::open(&path).is_err());
    }

    #[test]
    fn search_text_is_taken_literally() {
        assert_eq!(like_pattern("50%_a\\"), "%50\\%\\_a\\\\%");
    }
}
