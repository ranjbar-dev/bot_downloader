//! The channel gate: only members of a channel may use the bot.
//!
//! Telegram reports every join and leave as it happens, and those reports are
//! stored, so the answer usually comes from the database and is never stale.
//! Only for people nobody has reported yet does the bot ask Telegram once.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use tracing::warn;

use super::Session;
use super::limits::Reminder;
use crate::app::App;
use crate::telegram::ChatMemberUpdated;
use crate::util::now;

/// A request that has to wait until its sender has joined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub chat_id: i64,
    pub message_id: i64,
    pub url: String,
}

#[derive(Default)]
pub struct Gate {
    /// The latest blocked request per person.
    waiting: Mutex<HashMap<i64, Waiting>>,
    pub reminder: Reminder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Open,
    Closed,
    /// Telegram couldn't be asked.
    Unknown,
}

pub fn is_member(status: &str) -> bool {
    matches!(status, "member" | "administrator" | "creator")
}

impl Gate {
    pub async fn check(app: &App, session: &Session, user_id: i64) -> anyhow::Result<Verdict> {
        let settings = app.settings.get();
        let Some(channel) = settings.gate_channel.filter(|_| settings.gate_enabled) else {
            return Ok(Verdict::Open);
        };
        let status = match app.db.member_status(user_id).await? {
            Some(status) => status,
            None => match session.api.member_status(channel, user_id).await {
                Ok(status) => {
                    app.db.record_member(user_id, status.clone(), now()).await?;
                    status
                }
                Err(error) => {
                    warn!(%error, "can't check channel membership; is the bot an admin of the channel?");
                    return Ok(Verdict::Unknown);
                }
            },
        };
        Ok(if is_member(&status) { Verdict::Open } else { Verdict::Closed })
    }

    /// Someone joined, left or changed roles.
    pub async fn record(app: &App, change: ChatMemberUpdated) -> anyhow::Result<()> {
        if app.settings.get().gate_channel == Some(change.chat.id) {
            let member = change.new_chat_member;
            app.db.record_member(member.user.id, member.status, change.date).await?;
        }
        Ok(())
    }

    pub fn hold(&self, user_id: i64, request: Waiting) {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner).insert(user_id, request);
    }

    pub fn release(&self, user_id: i64) -> Option<Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner).remove(&user_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_current_members_count() {
        for (status, expected) in [
            ("member", true),
            ("administrator", true),
            ("creator", true),
            ("left", false),
            ("kicked", false),
            ("restricted", false),
        ] {
            assert_eq!(is_member(status), expected, "{status}");
        }
    }

    #[test]
    fn keeps_the_latest_request() {
        let gate = Gate::default();
        let request = |url: &str| Waiting { chat_id: 1, message_id: 2, url: url.into() };
        gate.hold(5, request("a"));
        gate.hold(5, request("b"));
        assert_eq!(gate.release(5), Some(request("b")));
        assert_eq!(gate.release(5), None);
    }
}
