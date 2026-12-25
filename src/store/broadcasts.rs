//! Messages to everyone who has used the bot.

use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef};
use rusqlite::{Row, params};
use serde::{Deserialize, Serialize};

use super::jobs::text_enum;
use super::{Db, DbResult};

text_enum! {
    BroadcastState {
        Running = "running",
        Done = "done",
        Stopped = "stopped",
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct BroadcastRow {
    pub id: i64,
    pub text: String,
    pub html: bool,
    pub state: BroadcastState,
    pub total: u32,
    pub sent: u32,
    pub failed: u32,
    /// Everyone up to this id has been handled; a restart continues after it.
    #[serde(skip)]
    pub last_user_id: i64,
    pub created_at: i64,
    pub finished_at: Option<i64>,
}

const COLUMNS: &str = "id, text, html, state, total, sent, failed, last_user_id, created_at, finished_at";

fn read(row: &Row<'_>) -> rusqlite::Result<BroadcastRow> {
    Ok(BroadcastRow {
        id: row.get(0)?,
        text: row.get(1)?,
        html: row.get(2)?,
        state: row.get(3)?,
        total: row.get(4)?,
        sent: row.get(5)?,
        failed: row.get(6)?,
        last_user_id: row.get(7)?,
        created_at: row.get(8)?,
        finished_at: row.get(9)?,
    })
}

impl Db {
    pub async fn add_broadcast(&self, text: String, html: bool, total: u32, now: i64) -> DbResult<i64> {
        self.run(move |db| {
            Ok(db.query_row(
                "INSERT INTO broadcasts (text, html, state, total, created_at) VALUES (?1, ?2, 'running', ?3, ?4)
                 RETURNING id",
                params![text, html, total, now],
                |row| row.get(0),
            )?)
        })
        .await
    }

    pub async fn broadcasts(&self, limit: u32) -> DbResult<Vec<BroadcastRow>> {
        self.run(move |db| {
            Ok(db
                .prepare_cached(&format!("SELECT {COLUMNS} FROM broadcasts ORDER BY id DESC LIMIT ?"))?
                .query_map([limit], read)?
                .collect::<Result<_, _>>()?)
        })
        .await
    }

    /// The oldest broadcast that still has people to reach.
    pub async fn active_broadcast(&self) -> DbResult<Option<BroadcastRow>> {
        self.run(|db| {
            Ok(db
                .prepare_cached(&format!(
                    "SELECT {COLUMNS} FROM broadcasts WHERE state = 'running' ORDER BY id LIMIT 1"
                ))?
                .query_map([], read)?
                .next()
                .transpose()?)
        })
        .await
    }

    /// Records one delivery attempt. False once the broadcast was stopped.
    pub async fn count_broadcast(&self, id: i64, user_id: i64, sent: bool) -> DbResult<bool> {
        self.run(move |db| {
            Ok(db
                .prepare_cached(
                    "UPDATE broadcasts SET sent = sent + ?3, failed = failed + NOT ?3, last_user_id = ?2
                     WHERE id = ?1 RETURNING state = 'running'",
                )?
                .query_row(params![id, user_id, sent], |row| row.get(0))?)
        })
        .await
    }

    pub async fn finish_broadcast(&self, id: i64, state: BroadcastState, now: i64) -> DbResult<bool> {
        self.run(move |db| {
            Ok(db.execute(
                "UPDATE broadcasts SET state = ?2, finished_at = ?3 WHERE id = ?1 AND state = 'running'",
                params![id, state, now],
            )? > 0)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn counts_and_stops() {
        let db = Db::in_memory();
        let id = db.add_broadcast("hi".into(), false, 3, 1).await.unwrap();
        assert!(db.count_broadcast(id, 10, true).await.unwrap());
        assert!(db.count_broadcast(id, 20, false).await.unwrap());
        let row = db.active_broadcast().await.unwrap().unwrap();
        assert_eq!((row.sent, row.failed, row.last_user_id), (1, 1, 20));
        assert!(db.finish_broadcast(id, BroadcastState::Stopped, 5).await.unwrap());
        assert!(!db.finish_broadcast(id, BroadcastState::Done, 6).await.unwrap());
        assert!(!db.count_broadcast(id, 30, true).await.unwrap());
        assert!(db.active_broadcast().await.unwrap().is_none());
        assert_eq!(db.broadcasts(10).await.unwrap()[0].state, BroadcastState::Stopped);
    }
}
