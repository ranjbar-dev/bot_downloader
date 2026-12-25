//! Download requests: the queue and its history.
//!
//! A job is a row first and a running task second, so nothing gets lost when
//! the program restarts: whatever wasn't finished goes back into the queue.

use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, Value, ValueRef};
use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};
use serde::{Deserialize, Serialize};

use super::{Db, DbResult, like_pattern};

macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }

        impl ToSql for $name {
            fn to_sql(&self, slot: Assign<'_>) -> rusqlite::Result<()> {
                self.as_str().to_sql(slot)
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                match value.as_str()? {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(FromSqlError::InvalidType),
                }
            }
        }
    };
}
pub(super) use text_enum;

text_enum! {
    JobState {
        // Accepted, but the user hasn't got the "In queue" message yet.
        New = "new",
        Queued = "queued",
        Running = "running",
        Done = "done",
        Failed = "failed",
        Cancelled = "cancelled",
    }
}

text_enum! {
    JobSource {
        Telegram = "telegram",
        // The "New link" box in the dashboard; nothing is sent to Telegram.
        Admin = "admin",
    }
}

#[derive(Clone, Debug)]
pub struct NewJob {
    pub source: JobSource,
    pub user_id: Option<i64>,
    pub chat_id: Option<i64>,
    pub message_id: Option<i64>,
    pub url: String,
    pub provider: String,
    pub quality: String,
    pub file_key: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct JobRow {
    pub id: i64,
    pub source: JobSource,
    pub state: JobState,
    pub user_id: Option<i64>,
    pub chat_id: Option<i64>,
    pub message_id: Option<i64>,
    pub status_message_id: Option<i64>,
    pub url: String,
    pub provider: String,
    pub quality: String,
    pub file_key: String,
    pub attempts: u32,
    pub delivered: bool,
    pub from_disk: bool,
    pub title: Option<String>,
    pub file_count: u32,
    pub bytes: i64,
    pub error_kind: Option<String>,
    pub error_detail: Option<String>,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// Name of the user, for lists.
    pub user_name: Option<String>,
}

/// How a job ended.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub error: Option<(String, String)>,
    pub title: Option<String>,
    pub file_count: u32,
    pub bytes: i64,
    pub from_disk: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct JobFilter {
    pub search: String,
    pub state: Option<JobState>,
    pub provider: String,
    pub user_id: Option<i64>,
}

const COLUMNS: &str = "j.id, j.source, j.state, j.user_id, j.chat_id, j.message_id, j.status_message_id, j.url,
    j.provider, j.quality, j.file_key, j.attempts, j.delivered, j.from_disk, j.title, j.file_count, j.bytes,
    j.error_kind, j.error_detail, j.created_at, j.started_at, j.finished_at,
    (SELECT u.name FROM users u WHERE u.user_id = j.user_id)";

fn read(row: &Row<'_>) -> rusqlite::Result<JobRow> {
    Ok(JobRow {
        id: row.get(0)?,
        source: row.get(1)?,
        state: row.get(2)?,
        user_id: row.get(3)?,
        chat_id: row.get(4)?,
        message_id: row.get(5)?,
        status_message_id: row.get(6)?,
        url: row.get(7)?,
        provider: row.get(8)?,
        quality: row.get(9)?,
        file_key: row.get(10)?,
        attempts: row.get(11)?,
        delivered: row.get(12)?,
        from_disk: row.get(13)?,
        title: row.get(14)?,
        file_count: row.get(15)?,
        bytes: row.get(16)?,
        error_kind: row.get(17)?,
        error_detail: row.get(18)?,
        created_at: row.get(19)?,
        started_at: row.get(20)?,
        finished_at: row.get(21)?,
        user_name: row.get(22)?,
    })
}

fn select(db: &Connection, rest: &str, values: impl rusqlite::Params) -> DbResult<Vec<JobRow>> {
    Ok(db
        .prepare_cached(&format!("SELECT {COLUMNS} FROM jobs j {rest}"))?
        .query_map(values, read)?
        .collect::<Result<_, _>>()?)
}

impl Db {
    /// Stores a request. None means this very message was already accepted.
    pub async fn add_job(&self, job: NewJob, state: JobState, now: i64) -> DbResult<Option<JobRow>> {
        self.run(move |db| {
            let id: Option<i64> = db
                .prepare_cached(
                    "INSERT INTO jobs (source, state, user_id, chat_id, message_id, url, provider, quality, file_key,
                         created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT DO NOTHING RETURNING id",
                )?
                .query_row(
                    params![
                        job.source,
                        state,
                        job.user_id,
                        job.chat_id,
                        job.message_id,
                        job.url,
                        job.provider,
                        job.quality,
                        job.file_key,
                        now
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            match id {
                Some(id) => Ok(select(db, "WHERE j.id = ?", [id])?.pop()),
                None => Ok(None),
            }
        })
        .await
    }

    pub async fn job(&self, id: i64) -> DbResult<Option<JobRow>> {
        self.run(move |db| Ok(select(db, "WHERE j.id = ?", [id])?.pop())).await
    }

    /// The job is ready to run; its progress goes into the given message.
    pub async fn queue_job(&self, id: i64, status_message_id: Option<i64>) -> DbResult<()> {
        self.run(move |db| {
            db.prepare_cached(
                "UPDATE jobs SET state = 'queued', status_message_id = ?2 WHERE id = ?1 AND state = 'new'",
            )?
            .execute(params![id, status_message_id])?;
            Ok(())
        })
        .await
    }

    /// Takes the oldest waiting job, if there is one.
    pub async fn claim_job(&self, now: i64) -> DbResult<Option<JobRow>> {
        self.run(move |db| {
            let id: Option<i64> = db
                .prepare_cached(
                    "UPDATE jobs SET state = 'running', started_at = ?1, attempts = attempts + 1
                     WHERE id = (SELECT id FROM jobs WHERE state = 'queued' ORDER BY id LIMIT 1) RETURNING id",
                )?
                .query_row([now], |row| row.get(0))
                .optional()?;
            match id {
                Some(id) => Ok(select(db, "WHERE j.id = ?", [id])?.pop()),
                None => Ok(None),
            }
        })
        .await
    }

    /// After a restart: running jobs start again from the beginning.
    pub async fn requeue_interrupted(&self) -> DbResult<usize> {
        self.run(|db| Ok(db.execute("UPDATE jobs SET state = 'queued' WHERE state = 'running'", [])?)).await
    }

    pub async fn requeue_job(&self, id: i64) -> DbResult<()> {
        self.run(move |db| {
            // Being interrupted isn't the job's fault, so it doesn't count.
            db.execute(
                "UPDATE jobs SET state = 'queued', attempts = max(0, attempts - 1) WHERE id = ? AND state = 'running'",
                [id],
            )?;
            Ok(())
        })
        .await
    }

    /// Accepted jobs whose first message was never sent.
    pub async fn unannounced_jobs(&self) -> DbResult<Vec<JobRow>> {
        self.run(|db| select(db, "WHERE j.state = 'new' ORDER BY j.id", [])).await
    }

    pub async fn mark_delivered(&self, id: i64) -> DbResult<()> {
        self.run(move |db| {
            db.execute("UPDATE jobs SET delivered = 1 WHERE id = ?", [id])?;
            Ok(())
        })
        .await
    }

    pub async fn finish_job(&self, id: i64, state: JobState, outcome: Outcome, now: i64) -> DbResult<()> {
        self.run(move |db| {
            let (kind, detail) = outcome.error.unzip();
            db.prepare_cached(
                "UPDATE jobs SET state = ?2, error_kind = ?3, error_detail = ?4, title = coalesce(?5, title),
                     file_count = ?6, bytes = ?7, from_disk = ?8, finished_at = ?9 WHERE id = ?1",
            )?
            .execute(params![
                id,
                state,
                kind,
                detail,
                outcome.title,
                outcome.file_count,
                outcome.bytes,
                outcome.from_disk,
                now
            ])?;
            Ok(())
        })
        .await
    }

    /// Cancels a job that hasn't started. False if it's no longer waiting.
    pub async fn cancel_waiting(&self, id: i64, now: i64) -> DbResult<bool> {
        self.run(move |db| {
            Ok(db.execute(
                "UPDATE jobs SET state = 'cancelled', finished_at = ?2 WHERE id = ?1 AND state IN ('new', 'queued')",
                params![id, now],
            )? > 0)
        })
        .await
    }

    /// Puts a failed or cancelled job back into the queue.
    pub async fn retry_job(&self, id: i64) -> DbResult<bool> {
        self.run(move |db| {
            Ok(db.execute(
                "UPDATE jobs SET state = 'new', attempts = 0, status_message_id = NULL, error_kind = NULL,
                     error_detail = NULL, started_at = NULL, finished_at = NULL, delivered = 0
                 WHERE id = ? AND state IN ('failed', 'cancelled')",
                [id],
            )? > 0)
        })
        .await
    }

    pub async fn waiting_count(&self) -> DbResult<u32> {
        self.run(|db| {
            Ok(db
                .prepare_cached("SELECT count(*) FROM jobs WHERE state IN ('new', 'queued')")?
                .query_row([], |row| row.get(0))?)
        })
        .await
    }

    /// Everything that is running or waiting, in the order it will be handled.
    pub async fn open_jobs(&self) -> DbResult<Vec<JobRow>> {
        self.run(|db| {
            select(
                db,
                "WHERE j.state IN ('new', 'queued', 'running') ORDER BY j.state <> 'running', j.id LIMIT 500",
                [],
            )
        })
        .await
    }

    /// One page of the history, newest first, and how many jobs match.
    pub async fn jobs(&self, filter: JobFilter, limit: u32, offset: u32) -> DbResult<(Vec<JobRow>, u32)> {
        self.run(move |db| {
            let mut conditions = vec!["1"];
            let mut values: Vec<Value> = Vec::new();
            let search = filter.search.trim();
            if !search.is_empty() {
                conditions.push(
                    r"(j.url LIKE ? ESCAPE '\' OR j.title LIKE ? ESCAPE '\' OR j.error_detail LIKE ? ESCAPE '\'
                       OR j.user_id IN (SELECT user_id FROM users WHERE name LIKE ? ESCAPE '\' OR username LIKE ? ESCAPE '\'))",
                );
                values.extend(std::iter::repeat_n(Value::from(like_pattern(search)), 5));
            }
            if let Some(state) = filter.state {
                conditions.push("j.state = ?");
                values.push(state.as_str().to_owned().into());
            }
            if !filter.provider.is_empty() {
                conditions.push("j.provider = ?");
                values.push(filter.provider.into());
            }
            if let Some(user_id) = filter.user_id {
                conditions.push("j.user_id = ?");
                values.push(user_id.into());
            }
            let condition = conditions.join(" AND ");
            let total = db
                .prepare_cached(&format!("SELECT count(*) FROM jobs j WHERE {condition}"))?
                .query_row(params_from_iter(values.iter()), |row| row.get(0))?;
            values.push(limit.into());
            values.push(offset.into());
            let rows = select(
                db,
                &format!("WHERE {condition} ORDER BY j.id DESC LIMIT ? OFFSET ?"),
                params_from_iter(values.iter()),
            )?;
            Ok((rows, total))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(chat_id: i64, message_id: i64, url: &str) -> NewJob {
        NewJob {
            source: JobSource::Telegram,
            user_id: Some(chat_id),
            chat_id: Some(chat_id),
            message_id: Some(message_id),
            url: url.into(),
            provider: "x".into(),
            quality: String::new(),
            file_key: "k".into(),
        }
    }

    #[tokio::test]
    async fn repeated_updates_do_not_download_twice() {
        let db = Db::in_memory();
        assert!(db.add_job(job(1, 10, "https://x.com/a"), JobState::New, 1).await.unwrap().is_some());
        assert!(db.add_job(job(1, 10, "https://x.com/a"), JobState::New, 1).await.unwrap().is_none());
        assert!(db.add_job(job(1, 10, "https://x.com/b"), JobState::New, 1).await.unwrap().is_some());
        assert!(db.add_job(job(1, 11, "https://x.com/a"), JobState::New, 1).await.unwrap().is_some());
        let admin =
            NewJob { source: JobSource::Admin, chat_id: None, message_id: None, ..job(0, 0, "https://x.com/a") };
        assert!(db.add_job(admin.clone(), JobState::Queued, 1).await.unwrap().is_some());
        assert!(db.add_job(admin, JobState::Queued, 1).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn jobs_run_in_order_and_survive_a_restart() {
        let db = Db::in_memory();
        for message in 1..=3 {
            let row = db.add_job(job(1, message, "https://x.com/a"), JobState::New, 1).await.unwrap().unwrap();
            assert_eq!(row.state, JobState::New);
            if message < 3 {
                db.queue_job(row.id, Some(100 + message)).await.unwrap();
            }
        }
        assert_eq!(db.waiting_count().await.unwrap(), 3);
        let first = db.claim_job(5).await.unwrap().unwrap();
        assert_eq!((first.message_id, first.attempts, first.state), (Some(1), 1, JobState::Running));
        assert_eq!(first.status_message_id, Some(101));

        assert_eq!(db.requeue_interrupted().await.unwrap(), 1);
        let again = db.claim_job(6).await.unwrap().unwrap();
        assert_eq!((again.id, again.attempts), (first.id, 2));
        db.requeue_job(again.id).await.unwrap();
        assert_eq!(db.claim_job(6).await.unwrap().unwrap().attempts, 2);

        db.finish_job(first.id, JobState::Done, Outcome { file_count: 1, bytes: 9, ..Outcome::default() }, 7)
            .await
            .unwrap();
        assert_eq!(db.claim_job(8).await.unwrap().unwrap().message_id, Some(2));
        assert!(db.claim_job(8).await.unwrap().is_none(), "a job without its first message must wait");
        assert_eq!(db.unannounced_jobs().await.unwrap().len(), 1);
        assert_eq!(db.open_jobs().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn cancel_retry_and_history() {
        let db = Db::in_memory();
        let row = db.add_job(job(1, 1, "https://x.com/100%"), JobState::Queued, 1).await.unwrap().unwrap();
        assert!(!db.retry_job(row.id).await.unwrap());
        assert!(db.cancel_waiting(row.id, 2).await.unwrap());
        assert!(!db.cancel_waiting(row.id, 2).await.unwrap());
        assert!(db.retry_job(row.id).await.unwrap());
        db.queue_job(row.id, None).await.unwrap();
        let running = db.claim_job(3).await.unwrap().unwrap();
        let outcome = Outcome { error: Some(("blocked".into(), "HTTP Error 403".into())), ..Outcome::default() };
        db.finish_job(running.id, JobState::Failed, outcome, 4).await.unwrap();
        let find = async |filter: JobFilter| db.jobs(filter, 10, 0).await.unwrap().1;
        assert_eq!(find(JobFilter { search: "0%".into(), ..JobFilter::default() }).await, 1);
        assert_eq!(find(JobFilter { search: "1%0".into(), ..JobFilter::default() }).await, 0);
        assert_eq!(find(JobFilter { search: "403".into(), ..JobFilter::default() }).await, 1);
        assert_eq!(find(JobFilter { state: Some(JobState::Done), ..JobFilter::default() }).await, 0);
        assert_eq!(find(JobFilter { provider: "x".into(), user_id: Some(1), ..JobFilter::default() }).await, 1);
        assert_eq!(db.prune_history(4).await.unwrap(), 0);
        assert_eq!(db.prune_history(5).await.unwrap(), 1);
    }
}
