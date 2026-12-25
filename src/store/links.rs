//! Direct download links.

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use super::{Db, DbResult};

#[derive(Clone, Debug)]
pub struct NewLink {
    pub token: String,
    pub job_id: i64,
    pub file_key: String,
    pub file: String,
    pub name: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct LinkRow {
    pub id: i64,
    pub token: String,
    pub job_id: Option<i64>,
    #[serde(skip)]
    pub file_key: String,
    #[serde(skip)]
    pub file: String,
    pub name: String,
    pub bytes: u64,
    pub created_at: i64,
    pub expires_at: i64,
    pub revoked_at: Option<i64>,
    pub hits: i64,
    pub sent_bytes: i64,
    pub last_hit_at: Option<i64>,
    /// The files may be gone early, e.g. to make room or by hand.
    pub on_disk: bool,
}

impl LinkRow {
    pub fn works(&self, now: i64) -> bool {
        self.revoked_at.is_none() && self.on_disk && now < self.expires_at
    }
}

const COLUMNS: &str = "l.id, l.token, l.job_id, l.file_key, l.file, l.name, l.bytes, l.created_at, l.expires_at,
    l.revoked_at, l.hits, l.sent_bytes, l.last_hit_at, EXISTS (SELECT 1 FROM files f WHERE f.key = l.file_key)";

fn read(row: &Row<'_>) -> rusqlite::Result<LinkRow> {
    Ok(LinkRow {
        id: row.get(0)?,
        token: row.get(1)?,
        job_id: row.get(2)?,
        file_key: row.get(3)?,
        file: row.get(4)?,
        name: row.get(5)?,
        bytes: row.get(6)?,
        created_at: row.get(7)?,
        expires_at: row.get(8)?,
        revoked_at: row.get(9)?,
        hits: row.get(10)?,
        sent_bytes: row.get(11)?,
        last_hit_at: row.get(12)?,
        on_disk: row.get(13)?,
    })
}

impl Db {
    pub async fn add_links(&self, links: Vec<NewLink>, now: i64, expires_at: i64) -> DbResult<()> {
        self.run(move |db| {
            let change = db.transaction()?;
            for link in links {
                change
                    .prepare_cached(
                        "INSERT INTO links (token, job_id, file_key, file, name, bytes, created_at, expires_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    )?
                    .execute(params![
                        link.token,
                        link.job_id,
                        link.file_key,
                        link.file,
                        link.name,
                        link.bytes,
                        now,
                        expires_at
                    ])?;
            }
            change.commit()?;
            Ok(())
        })
        .await
    }

    /// Restarts the clock of a job's links, once the user really has them.
    pub async fn restart_links(&self, job_id: i64, now: i64, expires_at: i64) -> DbResult<()> {
        self.run(move |db| {
            db.execute(
                "UPDATE links SET created_at = ?2, expires_at = ?3 WHERE job_id = ?1 AND revoked_at IS NULL",
                params![job_id, now, expires_at],
            )?;
            Ok(())
        })
        .await
    }

    /// Drops the links of an earlier, interrupted attempt.
    pub async fn drop_links(&self, job_id: i64) -> DbResult<()> {
        self.run(move |db| {
            db.execute("DELETE FROM links WHERE job_id = ?", [job_id])?;
            Ok(())
        })
        .await
    }

    pub async fn link(&self, token: String) -> DbResult<Option<LinkRow>> {
        self.run(move |db| {
            Ok(db
                .prepare_cached(&format!("SELECT {COLUMNS} FROM links l WHERE l.token = ?"))?
                .query_row([token], read)
                .optional()?)
        })
        .await
    }

    pub async fn job_links(&self, job_id: i64) -> DbResult<Vec<LinkRow>> {
        self.run(move |db| {
            Ok(db
                .prepare_cached(&format!("SELECT {COLUMNS} FROM links l WHERE l.job_id = ? ORDER BY l.id"))?
                .query_map([job_id], read)?
                .collect::<Result<_, _>>()?)
        })
        .await
    }

    pub async fn revoke_link(&self, id: i64, now: i64) -> DbResult<bool> {
        self.run(move |db| {
            Ok(db.execute("UPDATE links SET revoked_at = ?2 WHERE id = ?1 AND revoked_at IS NULL", params![id, now])?
                > 0)
        })
        .await
    }

    /// Counts a download. `started` is false for a resumed or split transfer.
    pub async fn count_transfer(&self, id: i64, started: bool, bytes: u64, now: i64) -> DbResult<()> {
        self.run(move |db| {
            db.prepare_cached(
                "UPDATE links SET hits = hits + ?2, sent_bytes = sent_bytes + ?3, last_hit_at = ?4 WHERE id = ?1",
            )?
            .execute(params![id, started, bytes, now])?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{JobSource, JobState, NewJob};

    #[tokio::test]
    async fn links_live_and_die_with_time_and_files() {
        let db = Db::in_memory();
        let job = NewJob {
            source: JobSource::Admin,
            user_id: None,
            chat_id: None,
            message_id: None,
            url: "https://x.com/a".into(),
            provider: "x".into(),
            quality: String::new(),
            file_key: "k".into(),
        };
        let job = db.add_job(job, JobState::Queued, 1).await.unwrap().unwrap().id;
        let link = NewLink {
            token: "t".into(),
            job_id: job,
            file_key: "k".into(),
            file: "a.mp4".into(),
            name: "A.mp4".into(),
            bytes: 5,
        };
        db.add_links(vec![link], 10, 20).await.unwrap();
        let row = db.link("t".into()).await.unwrap().unwrap();
        assert!(!row.works(15), "no file on disk");
        db.save_file(crate::store::FileEntry {
            key: "k".into(),
            url: String::new(),
            provider: "x".into(),
            title: None,
            items: vec![],
            bytes: 5,
            created_at: 1,
            expires_at: 20,
        })
        .await
        .unwrap();
        let row = db.link("t".into()).await.unwrap().unwrap();
        assert!(row.works(19));
        assert!(!row.works(20), "the last second is not included");

        db.restart_links(job, 15, 25).await.unwrap();
        db.count_transfer(row.id, true, 3, 16).await.unwrap();
        db.count_transfer(row.id, false, 2, 17).await.unwrap();
        let row = db.job_links(job).await.unwrap().remove(0);
        assert_eq!((row.expires_at, row.hits, row.sent_bytes, row.last_hit_at), (25, 1, 5, Some(17)));

        assert!(db.revoke_link(row.id, 18).await.unwrap());
        assert!(!db.revoke_link(row.id, 18).await.unwrap());
        assert!(!db.link("t".into()).await.unwrap().unwrap().works(19));
        db.drop_links(job).await.unwrap();
        assert!(db.link("t".into()).await.unwrap().is_none());
    }
}
