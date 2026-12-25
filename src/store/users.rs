//! People who have written to the bot.

use rusqlite::{OptionalExtension, Row, params, params_from_iter};
use serde::{Deserialize, Serialize};

use super::{Db, DbResult, like_pattern};

/// What Telegram tells about the sender of a message.
#[derive(Clone, Debug, Default)]
pub struct Person {
    pub id: i64,
    pub username: Option<String>,
    pub name: String,
    pub language: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct UserRow {
    pub id: i64,
    pub username: Option<String>,
    pub name: String,
    pub language: Option<String>,
    pub first_seen: i64,
    pub last_seen: i64,
    pub banned_at: Option<i64>,
    pub ban_reason: Option<String>,
    /// Telegram says the user blocked the bot or deleted the account.
    pub unreachable: bool,
    /// Last known status in the gate channel.
    pub member: Option<String>,
    pub requests: i64,
    pub done: i64,
    pub bytes: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserFilter {
    #[default]
    All,
    Banned,
    Members,
    Outside,
    Unreachable,
}

const COLUMNS: &str = "u.user_id, u.username, u.name, u.language, u.first_seen, u.last_seen, u.banned_at,
    u.ban_reason, u.unreachable, m.status,
    (SELECT count(*) FROM jobs j WHERE j.user_id = u.user_id),
    (SELECT count(*) FROM jobs j WHERE j.user_id = u.user_id AND j.state = 'done'),
    (SELECT coalesce(sum(j.bytes), 0) FROM jobs j WHERE j.user_id = u.user_id AND j.state = 'done')";

fn read(row: &Row<'_>) -> rusqlite::Result<UserRow> {
    Ok(UserRow {
        id: row.get(0)?,
        username: row.get(1)?,
        name: row.get(2)?,
        language: row.get(3)?,
        first_seen: row.get(4)?,
        last_seen: row.get(5)?,
        banned_at: row.get(6)?,
        ban_reason: row.get(7)?,
        unreachable: row.get(8)?,
        member: row.get(9)?,
        requests: row.get(10)?,
        done: row.get(11)?,
        bytes: row.get(12)?,
    })
}

impl Db {
    /// Remembers the sender of a message; tells whether they are banned.
    pub async fn touch_user(&self, person: Person, now: i64) -> DbResult<bool> {
        self.run(move |db| {
            Ok(db
                .prepare_cached(
                    "INSERT INTO users (user_id, username, name, language, first_seen, last_seen)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                     ON CONFLICT (user_id) DO UPDATE SET username = excluded.username, name = excluded.name,
                         language = coalesce(excluded.language, language), last_seen = excluded.last_seen,
                         unreachable = 0
                     RETURNING banned_at IS NOT NULL",
                )?
                .query_row(params![person.id, person.username, person.name, person.language, now], |row| row.get(0))?)
        })
        .await
    }

    pub async fn user(&self, id: i64) -> DbResult<Option<UserRow>> {
        self.run(move |db| {
            Ok(db
                .prepare_cached(&format!(
                    "SELECT {COLUMNS} FROM users u LEFT JOIN members m USING (user_id) WHERE u.user_id = ?"
                ))?
                .query_row([id], read)
                .optional()?)
        })
        .await
    }

    /// One page of users, most recently active first, and how many match.
    pub async fn users(
        &self,
        search: String,
        filter: UserFilter,
        limit: u32,
        offset: u32,
    ) -> DbResult<(Vec<UserRow>, u32)> {
        self.run(move |db| {
            let mut conditions = vec!["1"];
            let mut values: Vec<rusqlite::types::Value> = Vec::new();
            let search = search.trim().trim_start_matches('@');
            if !search.is_empty() {
                conditions.push(r"(u.name LIKE ? ESCAPE '\' OR u.username LIKE ? ESCAPE '\' OR u.user_id = ?)");
                values.push(like_pattern(search).into());
                values.push(like_pattern(search).into());
                values.push(search.parse::<i64>().unwrap_or(0).into());
            }
            conditions.push(match filter {
                UserFilter::All => "1",
                UserFilter::Banned => "u.banned_at IS NOT NULL",
                UserFilter::Members => "m.status IN ('member', 'administrator', 'creator')",
                UserFilter::Outside => "(m.status IS NULL OR m.status NOT IN ('member', 'administrator', 'creator'))",
                UserFilter::Unreachable => "u.unreachable",
            });
            let from = format!("FROM users u LEFT JOIN members m USING (user_id) WHERE {}", conditions.join(" AND "));
            let total = db
                .prepare_cached(&format!("SELECT count(*) {from}"))?
                .query_row(params_from_iter(values.iter()), |row| row.get(0))?;
            values.push(limit.into());
            values.push(offset.into());
            let rows = db
                .prepare_cached(&format!(
                    "SELECT {COLUMNS} {from} ORDER BY u.last_seen DESC, u.user_id LIMIT ? OFFSET ?"
                ))?
                .query_map(params_from_iter(values.iter()), read)?
                .collect::<Result<_, _>>()?;
            Ok((rows, total))
        })
        .await
    }

    /// Bans with a reason, or lifts the ban with None. False if there is no such user.
    pub async fn set_ban(&self, id: i64, ban: Option<(i64, String)>) -> DbResult<bool> {
        self.run(move |db| {
            let (at, reason) = ban.unzip();
            Ok(db.execute(
                "UPDATE users SET banned_at = ?2, ban_reason = ?3 WHERE user_id = ?1",
                params![id, at, reason],
            )? > 0)
        })
        .await
    }

    pub async fn set_unreachable(&self, id: i64) -> DbResult<()> {
        self.run(move |db| {
            db.execute("UPDATE users SET unreachable = 1 WHERE user_id = ?", [id])?;
            Ok(())
        })
        .await
    }

    /// The next people a broadcast goes to, in order of their id.
    pub async fn broadcast_targets(&self, after: i64, limit: u32) -> DbResult<Vec<i64>> {
        self.run(move |db| {
            Ok(db
                .prepare_cached(
                    "SELECT user_id FROM users WHERE user_id > ? AND banned_at IS NULL AND NOT unreachable
                     ORDER BY user_id LIMIT ?",
                )?
                .query_map(params![after, limit], |row| row.get(0))?
                .collect::<Result<_, _>>()?)
        })
        .await
    }

    pub async fn broadcast_audience(&self) -> DbResult<u32> {
        self.run(|db| {
            Ok(db.query_row("SELECT count(*) FROM users WHERE banned_at IS NULL AND NOT unreachable", [], |row| {
                row.get(0)
            })?)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(id: i64, name: &str, username: Option<&str>) -> Person {
        Person { id, name: name.into(), username: username.map(Into::into), language: None }
    }

    #[tokio::test]
    async fn remembers_people_and_bans() {
        let db = Db::in_memory();
        assert!(!db.touch_user(person(5, "Ali", Some("ali")), 100).await.unwrap());
        assert!(db.set_ban(5, Some((110, "spam".into()))).await.unwrap());
        assert!(!db.set_ban(6, None).await.unwrap());
        assert!(db.touch_user(person(5, "Ali R", None), 200).await.unwrap());
        let user = db.user(5).await.unwrap().unwrap();
        assert_eq!((user.first_seen, user.last_seen), (100, 200));
        assert_eq!((user.name.as_str(), user.username), ("Ali R", None));
        assert_eq!(user.ban_reason.as_deref(), Some("spam"));
        db.set_ban(5, None).await.unwrap();
        assert!(db.user(5).await.unwrap().unwrap().banned_at.is_none());
        assert!(db.user(9).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn searches_and_filters() {
        let db = Db::in_memory();
        db.touch_user(person(1, "Sara", Some("sara_1")), 10).await.unwrap();
        db.touch_user(person(2, "100% Ali", None), 20).await.unwrap();
        db.touch_user(person(333, "Reza", None), 30).await.unwrap();
        db.record_member(1, "member".into(), 1).await.unwrap();
        db.set_ban(2, Some((5, String::new()))).await.unwrap();
        db.set_unreachable(333).await.unwrap();
        let ids = async |search: &str, filter| {
            let (rows, total) = db.users(search.into(), filter, 10, 0).await.unwrap();
            assert_eq!(rows.len(), total as usize);
            rows.into_iter().map(|row| row.id).collect::<Vec<_>>()
        };
        assert_eq!(ids("", UserFilter::All).await, [333, 2, 1]);
        assert_eq!(ids("@SARA_", UserFilter::All).await, [1]);
        assert_eq!(ids("%", UserFilter::All).await, [2]);
        assert_eq!(ids("333", UserFilter::All).await, [333]);
        assert_eq!(ids("", UserFilter::Banned).await, [2]);
        assert_eq!(ids("", UserFilter::Members).await, [1]);
        assert_eq!(ids("", UserFilter::Outside).await, [333, 2]);
        assert_eq!(ids("", UserFilter::Unreachable).await, [333]);
        assert_eq!(db.broadcast_targets(0, 10).await.unwrap(), [1]);
        assert_eq!(db.broadcast_audience().await.unwrap(), 1);
    }
}
