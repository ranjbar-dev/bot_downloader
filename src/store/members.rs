//! Membership of the gate channel.

use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

use super::{Db, DbResult};

/// Events can arrive out of order, so an older one never replaces a newer one.
const UPSERT: &str = "INSERT INTO members (user_id, status, updated_at) VALUES (?1, ?2, ?3)
    ON CONFLICT (user_id) DO UPDATE SET status = excluded.status, updated_at = excluded.updated_at
    WHERE excluded.updated_at >= members.updated_at";

impl Db {
    pub async fn record_member(&self, user_id: i64, status: String, updated_at: i64) -> DbResult<()> {
        self.run(move |db| {
            db.prepare_cached(UPSERT)?.execute(params![user_id, status, updated_at])?;
            Ok(())
        })
        .await
    }

    /// The last known status, or None if nothing was ever heard about the user.
    pub async fn member_status(&self, user_id: i64) -> DbResult<Option<String>> {
        self.run(move |db| {
            Ok(db
                .prepare_cached("SELECT status FROM members WHERE user_id = ?")?
                .query_row([user_id], |row| row.get(0))
                .optional()?)
        })
        .await
    }

    /// Needed when the gate moves to another channel: old answers are void.
    pub async fn forget_members(&self) -> DbResult<()> {
        self.run(|db| {
            db.execute("DELETE FROM members", [])?;
            Ok(())
        })
        .await
    }

    /// Copies the members table of the old Go version (its members.db).
    pub async fn import_members(&self, old: PathBuf) -> DbResult<usize> {
        self.run(move |db| {
            let source = Connection::open_with_flags(&old, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let mut rows = source.prepare("SELECT user_id, status, updated_at FROM members")?;
            let mut rows = rows.query([])?;
            let change = db.transaction()?;
            let mut count = 0;
            while let Some(row) = rows.next()? {
                change
                    .execute(UPSERT, params![row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?])?;
                count += 1;
            }
            change.commit()?;
            Ok(count)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn newer_events_win() {
        let db = Db::in_memory();
        assert_eq!(db.member_status(1).await.unwrap(), None);
        db.record_member(1, "member".into(), 100).await.unwrap();
        assert_eq!(db.member_status(1).await.unwrap().as_deref(), Some("member"));
        db.record_member(1, "left".into(), 50).await.unwrap();
        assert_eq!(db.member_status(1).await.unwrap().as_deref(), Some("member"));
        db.record_member(1, "left".into(), 150).await.unwrap();
        assert_eq!(db.member_status(1).await.unwrap().as_deref(), Some("left"));
        db.forget_members().await.unwrap();
        assert_eq!(db.member_status(1).await.unwrap(), None);
    }

    #[tokio::test]
    async fn imports_the_old_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("members.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE members (user_id INTEGER PRIMARY KEY, status TEXT NOT NULL, updated_at INTEGER NOT NULL);
                 INSERT INTO members VALUES (7, 'creator', 10), (8, 'left', 20);",
            )
            .unwrap();
        let db = Db::in_memory();
        db.record_member(8, "member".into(), 30).await.unwrap();
        assert_eq!(db.import_members(path.clone()).await.unwrap(), 2);
        assert_eq!(db.member_status(7).await.unwrap().as_deref(), Some("creator"));
        assert_eq!(db.member_status(8).await.unwrap().as_deref(), Some("member"));
        assert!(db.import_members(dir.path().join("missing.db")).await.is_err());
    }
}
