//! Dashboard accounts and their sessions.

use rusqlite::{OptionalExtension, params};

use super::{Db, DbResult};

#[derive(Clone, Debug)]
pub struct AdminRow {
    pub id: i64,
    pub username: String,
    pub password_hash: String,
}

#[derive(Clone, Debug)]
pub struct SessionRow {
    pub token_hash: String,
    pub admin_id: i64,
    pub username: String,
    pub created_at: i64,
    pub last_seen: i64,
}

impl Db {
    /// Creates the account or replaces its password. Old sessions end.
    pub async fn set_admin(&self, username: String, password_hash: String, now: i64) -> DbResult<()> {
        self.run(move |db| {
            let change = db.transaction()?;
            let id: i64 = change.query_row(
                "INSERT INTO admins (username, password_hash, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (username) DO UPDATE SET password_hash = ?2, updated_at = ?3 RETURNING id",
                params![username, password_hash, now],
                |row| row.get(0),
            )?;
            change.execute("DELETE FROM sessions WHERE admin_id = ?", [id])?;
            change.commit()?;
            Ok(())
        })
        .await
    }

    pub async fn admin(&self, username: String) -> DbResult<Option<AdminRow>> {
        self.run(move |db| {
            Ok(db
                .query_row("SELECT id, username, password_hash FROM admins WHERE username = ?", [username], |row| {
                    Ok(AdminRow { id: row.get(0)?, username: row.get(1)?, password_hash: row.get(2)? })
                })
                .optional()?)
        })
        .await
    }

    pub async fn add_session(
        &self,
        token_hash: String,
        admin_id: i64,
        ip: String,
        user_agent: String,
        now: i64,
    ) -> DbResult<()> {
        self.run(move |db| {
            db.execute(
                "INSERT INTO sessions (token_hash, admin_id, created_at, last_seen, ip, user_agent)
                 VALUES (?1, ?2, ?3, ?3, ?4, ?5)",
                params![token_hash, admin_id, now, ip, user_agent],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn session(&self, token_hash: String) -> DbResult<Option<SessionRow>> {
        self.run(move |db| {
            Ok(db
                .prepare_cached(
                    "SELECT s.token_hash, s.admin_id, a.username, s.created_at, s.last_seen
                     FROM sessions s JOIN admins a ON a.id = s.admin_id WHERE s.token_hash = ?",
                )?
                .query_row([token_hash], |row| {
                    Ok(SessionRow {
                        token_hash: row.get(0)?,
                        admin_id: row.get(1)?,
                        username: row.get(2)?,
                        created_at: row.get(3)?,
                        last_seen: row.get(4)?,
                    })
                })
                .optional()?)
        })
        .await
    }

    pub async fn touch_session(&self, token_hash: String, now: i64) -> DbResult<()> {
        self.run(move |db| {
            db.execute("UPDATE sessions SET last_seen = ?2 WHERE token_hash = ?1", params![token_hash, now])?;
            Ok(())
        })
        .await
    }

    pub async fn end_session(&self, token_hash: String) -> DbResult<()> {
        self.run(move |db| {
            db.execute("DELETE FROM sessions WHERE token_hash = ?", [token_hash])?;
            Ok(())
        })
        .await
    }

    pub async fn end_all_sessions(&self, admin_id: i64) -> DbResult<usize> {
        self.run(move |db| Ok(db.execute("DELETE FROM sessions WHERE admin_id = ?", [admin_id])?)).await
    }

    /// Removes sessions that are too old or haven't been used for a while.
    pub async fn prune_sessions(&self, created_before: i64, seen_before: i64) -> DbResult<usize> {
        self.run(move |db| {
            Ok(db.execute(
                "DELETE FROM sessions WHERE created_at < ?1 OR last_seen < ?2",
                params![created_before, seen_before],
            )?)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_new_password_ends_old_sessions() {
        let db = Db::in_memory();
        db.set_admin("Admin".into(), "one".into(), 1).await.unwrap();
        let admin = db.admin("admin".into()).await.unwrap().unwrap();
        assert_eq!(admin.username, "Admin");
        db.add_session("h1".into(), admin.id, "1.2.3.4".into(), "test".into(), 10).await.unwrap();
        db.touch_session("h1".into(), 20).await.unwrap();
        let session = db.session("h1".into()).await.unwrap().unwrap();
        assert_eq!((session.username.as_str(), session.created_at, session.last_seen), ("Admin", 10, 20));

        db.set_admin("ADMIN".into(), "two".into(), 30).await.unwrap();
        assert!(db.session("h1".into()).await.unwrap().is_none());
        assert_eq!(db.admin("admin".into()).await.unwrap().unwrap().password_hash, "two");
    }

    #[tokio::test]
    async fn sessions_end_and_expire() {
        let db = Db::in_memory();
        db.set_admin("a".into(), "x".into(), 1).await.unwrap();
        let id = db.admin("a".into()).await.unwrap().unwrap().id;
        for (hash, now) in [("old", 10), ("idle", 50), ("fresh", 100)] {
            db.add_session(hash.into(), id, String::new(), String::new(), now).await.unwrap();
        }
        assert_eq!(db.prune_sessions(20, 60).await.unwrap(), 2);
        db.end_session("fresh".into()).await.unwrap();
        assert_eq!(db.end_all_sessions(id).await.unwrap(), 0);
        assert!(db.admin("b".into()).await.unwrap().is_none());
    }
}
