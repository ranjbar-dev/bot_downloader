//! Numbers for the overview page.

use rusqlite::params;
use serde::Serialize;

use super::{Db, DbResult};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DayCount {
    /// "2026-12-25" in the admin's time zone.
    pub day: String,
    pub done: i64,
    pub failed: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NameCount {
    pub name: String,
    pub count: i64,
    pub failed: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Totals {
    pub done: i64,
    pub failed: i64,
    pub bytes: i64,
    pub from_disk: i64,
    pub people: i64,
    pub link_bytes: i64,
}

impl Db {
    pub async fn totals(&self, since: i64, until: i64) -> DbResult<Totals> {
        self.run(move |db| {
            let mut totals = db
                .prepare_cached(
                    "SELECT coalesce(sum(state = 'done'), 0), coalesce(sum(state = 'failed'), 0),
                         coalesce(sum(bytes * (state = 'done')), 0), coalesce(sum(from_disk AND state = 'done'), 0),
                         count(DISTINCT user_id)
                     FROM jobs WHERE created_at >= ?1 AND created_at < ?2",
                )?
                .query_row(params![since, until], |row| {
                    Ok(Totals {
                        done: row.get(0)?,
                        failed: row.get(1)?,
                        bytes: row.get(2)?,
                        from_disk: row.get(3)?,
                        people: row.get(4)?,
                        link_bytes: 0,
                    })
                })?;
            totals.link_bytes = db
                .prepare_cached(
                    "SELECT coalesce(sum(sent_bytes), 0) FROM links WHERE created_at >= ?1 AND created_at < ?2",
                )?
                .query_row(params![since, until], |row| row.get(0))?;
            Ok(totals)
        })
        .await
    }

    /// Downloads per day. `offset` is the admin's distance from UTC in seconds.
    pub async fn per_day(&self, since: i64, offset: i64) -> DbResult<Vec<DayCount>> {
        self.run(move |db| {
            Ok(db
                .prepare_cached(
                    "SELECT date(created_at + ?2, 'unixepoch') AS day, sum(state = 'done'), sum(state = 'failed')
                     FROM jobs WHERE created_at >= ?1 GROUP BY day ORDER BY day",
                )?
                .query_map(params![since, offset], |row| {
                    Ok(DayCount { day: row.get(0)?, done: row.get(1)?, failed: row.get(2)? })
                })?
                .collect::<Result<_, _>>()?)
        })
        .await
    }

    pub async fn per_site(&self, since: i64) -> DbResult<Vec<NameCount>> {
        self.run(move |db| {
            Ok(db
                .prepare_cached(
                    "SELECT provider, count(*), sum(state = 'failed') FROM jobs
                     WHERE created_at >= ? AND state IN ('done', 'failed') GROUP BY provider ORDER BY 2 DESC, 1",
                )?
                .query_map([since], |row| Ok(NameCount { name: row.get(0)?, count: row.get(1)?, failed: row.get(2)? }))?
                .collect::<Result<_, _>>()?)
        })
        .await
    }

    pub async fn top_errors(&self, since: i64) -> DbResult<Vec<NameCount>> {
        self.run(move |db| {
            Ok(db
                .prepare_cached(
                    "SELECT coalesce(error_kind, 'other'), count(*) FROM jobs
                     WHERE created_at >= ? AND state = 'failed' GROUP BY 1 ORDER BY 2 DESC, 1 LIMIT 8",
                )?
                .query_map([since], |row| {
                    let count = row.get(1)?;
                    Ok(NameCount { name: row.get(0)?, count, failed: count })
                })?
                .collect::<Result<_, _>>()?)
        })
        .await
    }

    pub async fn user_count(&self) -> DbResult<i64> {
        self.run(|db| Ok(db.query_row("SELECT count(*) FROM users", [], |row| row.get(0))?)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{JobSource, JobState, NewJob, Outcome};

    #[tokio::test]
    async fn adds_up() {
        let db = Db::in_memory();
        let day = 86_400;
        for (index, (created, state)) in [
            (day + 10, JobState::Done),
            (day + 20, JobState::Failed),
            (2 * day - 5, JobState::Done),
            (3 * day, JobState::Cancelled),
        ]
        .into_iter()
        .enumerate()
        {
            let job = NewJob {
                source: JobSource::Telegram,
                user_id: Some(7),
                chat_id: Some(7),
                message_id: Some(i64::try_from(index).unwrap()),
                url: "https://x.com/a".into(),
                provider: "x".into(),
                quality: String::new(),
                file_key: "k".into(),
            };
            let id = db.add_job(job, JobState::Queued, created).await.unwrap().unwrap().id;
            let outcome = Outcome {
                bytes: 100,
                error: (state == JobState::Failed).then(|| ("blocked".to_owned(), String::new())),
                ..Outcome::default()
            };
            db.finish_job(id, state, outcome, created + 1).await.unwrap();
        }
        let totals = db.totals(0, 10 * day).await.unwrap();
        assert_eq!((totals.done, totals.failed, totals.bytes, totals.people), (2, 1, 200, 1));
        assert_eq!(db.totals(0, 5).await.unwrap(), Totals::default());

        let days = db.per_day(0, 0).await.unwrap();
        assert_eq!(days[0], DayCount { day: "1970-01-02".into(), done: 2, failed: 1 });
        // Ten seconds further east, the last download falls on the next day.
        assert_eq!(db.per_day(0, 10).await.unwrap()[1].done, 1);
        assert_eq!(db.per_site(0).await.unwrap()[0], NameCount { name: "x".into(), count: 3, failed: 1 });
        assert_eq!(db.top_errors(0).await.unwrap()[0].name, "blocked");
    }
}
