//! The bot itself: its connection to Telegram and the update loop.

mod gate;
mod handlers;
mod limits;
pub mod send;
pub mod text;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::{Notify, watch};
use tokio_util::task::TaskTracker;
use tracing::{debug, error, info, warn};

pub use gate::Gate;
pub use limits::RateLimiter;
pub use send::Delivery;

use crate::app::App;
use crate::engine::Engine;
use crate::store::JobRow;
use crate::telegram::{ApiError, BotApi, Flood, SendOptions};
use crate::util::now;

/// A verified connection for one bot token.
pub struct Session {
    pub api: BotApi,
    pub id: i64,
    pub username: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state", content = "problem")]
pub enum BotState {
    Starting,
    /// No token has been set yet.
    NoToken,
    Running,
    Problem(String),
}

#[derive(Clone, Debug, Serialize)]
pub struct BotStatus {
    #[serde(flatten)]
    pub state: BotState,
    pub username: Option<String>,
    pub since: i64,
}

/// Shared handle to the current connection.
pub struct Telegram {
    session: watch::Sender<Option<Arc<Session>>>,
    status: Mutex<BotStatus>,
    pub flood: Flood,
    reconnect: Notify,
}

impl Default for Telegram {
    fn default() -> Self {
        Self {
            session: watch::Sender::new(None),
            status: Mutex::new(BotStatus { state: BotState::Starting, username: None, since: now() }),
            flood: Flood::default(),
            reconnect: Notify::new(),
        }
    }
}

impl Telegram {
    pub fn session(&self) -> Option<Arc<Session>> {
        self.session.borrow().clone()
    }

    /// Waits until the bot is connected.
    pub async fn wait_for_session(&self) -> Arc<Session> {
        let mut session = self.session.subscribe();
        loop {
            if let Some(session) = session.borrow_and_update().clone() {
                return session;
            }
            if session.changed().await.is_err() {
                // Only when the whole program ends.
                std::future::pending::<()>().await;
            }
        }
    }

    pub fn status(&self) -> BotStatus {
        self.status.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn set_status(&self, state: BotState) {
        let username = self.session().map(|session| session.username.clone());
        let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
        if status.state != state || status.username != username {
            *status = BotStatus { state, username, since: now() };
        }
    }

    /// Drops the connection and starts over, e.g. with a new token.
    pub fn reconnect(&self) {
        self.reconnect.notify_one();
    }

    /// Sends a message that isn't worth failing for.
    pub async fn say(&self, session: &Session, chat_id: i64, text: &str, options: &SendOptions) {
        let sent = self.flood.patiently(|| session.api.send_message(chat_id, text, options)).await;
        if let Err(error) = sent {
            warn!(%error, "can't send a message");
        }
    }

    /// Turns a job's progress message into its final word.
    pub async fn replace_status(&self, job: &JobRow, text: &str) {
        let (Some(session), Some(chat_id)) = (self.session(), job.chat_id) else {
            return;
        };
        if let Some(message_id) = job.status_message_id {
            let edited = self.flood.patiently(|| session.api.edit_message(chat_id, message_id, text)).await;
            match edited {
                Ok(()) => return,
                Err(error) if error.is_unreachable_person() => return,
                Err(error) => debug!(%error, "can't change a progress message, sending a new one"),
            }
        }
        self.say(&session, chat_id, text, &SendOptions::default()).await;
    }

    pub async fn remove_status(&self, job: &JobRow) {
        let (Some(session), Some(chat_id), Some(message_id)) = (self.session(), job.chat_id, job.status_message_id)
        else {
            return;
        };
        match session.api.delete_message(chat_id, message_id).await {
            Err(error) if !error.is_message_gone() => debug!(%error, "can't delete a progress message"),
            _ => {}
        }
    }

    /// Connects, receives updates, and starts over whenever something breaks.
    pub async fn run(app: Arc<App>) {
        let mut pause = FIRST_PAUSE;
        while !app.shutdown.is_cancelled() {
            let state = tokio::select! {
                () = app.shutdown.cancelled() => break,
                () = app.telegram.reconnect.notified() => {
                    info!("reconnecting to Telegram");
                    pause = FIRST_PAUSE;
                    app.telegram.close(BotState::Starting);
                    continue;
                }
                problem = connect_and_poll(&app, &mut pause) => problem,
            };
            match &state {
                BotState::Problem(problem) => warn!(problem, "no connection to Telegram"),
                BotState::NoToken => warn!("no bot token yet; set one in the dashboard"),
                _ => {}
            }
            app.telegram.close(state);
            tokio::select! {
                () = app.shutdown.cancelled() => break,
                () = app.telegram.reconnect.notified() => pause = FIRST_PAUSE,
                () = tokio::time::sleep(pause) => pause = (pause * 2).min(LONGEST_PAUSE),
            }
        }
    }

    fn close(&self, state: BotState) {
        self.session.send_replace(None);
        self.set_status(state);
    }
}

const FIRST_PAUSE: Duration = Duration::from_secs(2);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// Short hiccups while receiving updates don't end the connection.
const HICCUPS: u32 = 5;
/// How long new updates wait for the handling of earlier ones.
const HANDLING: Duration = Duration::from_secs(10);

/// Returns why the connection ended.
async fn connect_and_poll(app: &Arc<App>, pause: &mut Duration) -> BotState {
    let problem = |error: &dyn std::fmt::Display| BotState::Problem(error.to_string());
    let token = match app.settings.bot_token(&app.config).await {
        Ok(Some(token)) => token,
        Ok(None) => return BotState::NoToken,
        Err(error) => return problem(&error),
    };
    let api = match BotApi::new(&app.config.bot_api_url, &token, app.config.bot_api_is_local()) {
        Ok(api) => api,
        Err(error) => return problem(&error),
    };
    let me = match api.get_me().await {
        Ok(me) => me,
        Err(error) => return problem(&explain(&error)),
    };
    // While a webhook is set, Telegram doesn't let a bot ask for updates.
    if let Err(error) = api.delete_webhook().await {
        return problem(&explain(&error));
    }
    let session = Arc::new(Session { api, id: me.id, username: me.username });
    info!(bot = session.username, "connected to Telegram");
    app.telegram.session.send_replace(Some(session.clone()));
    app.telegram.set_status(BotState::Running);
    *pause = FIRST_PAUSE;
    Engine::announce_leftovers(app, &session).await;
    problem(&explain(&poll(app, &session).await))
}

/// Receives updates until something is seriously wrong.
///
/// Telegram repeats updates until a later request confirms them. Handling
/// happens before that, so a crash in between loses nothing; the database
/// recognises requests it has already accepted.
async fn poll(app: &Arc<App>, session: &Arc<Session>) -> ApiError {
    let mut offset = None;
    let mut hiccups = 0;
    loop {
        let updates = match session.api.get_updates(offset).await {
            Ok(updates) => updates,
            Err(error) => {
                hiccups += 1;
                let serious = matches!(error.code(), Some(401 | 404 | 409));
                if serious || hiccups > HICCUPS {
                    return error;
                }
                debug!(%error, "can't get updates");
                let wait = error.retry_after().unwrap_or_else(|| u64::from(hiccups));
                tokio::time::sleep(Duration::from_secs(wait)).await;
                continue;
            }
        };
        if hiccups > 0 {
            hiccups = 0;
            info!("receiving updates again");
        }
        let handling = TaskTracker::new();
        for update in updates {
            offset = Some(update.update_id + 1);
            handling.spawn(handlers::handle(app.clone(), session.clone(), update));
        }
        handling.close();
        if tokio::time::timeout(HANDLING, handling.wait()).await.is_err() {
            debug!("some updates take longer, continuing with the next ones");
        }
    }
}

/// Telegram's most common complaints in words that say what to do.
fn explain(error: &ApiError) -> String {
    match error.code() {
        Some(401 | 404) => "Telegram doesn't accept the bot token. Set a new one in the settings.".to_owned(),
        Some(409) => "Another program is using the same bot token. Stop it, or create a new token.".to_owned(),
        _ => {
            if matches!(error, ApiError::Unreachable { .. }) {
                error!(%error, "the Bot API server doesn't answer");
                "The Bot API server doesn't answer. Check that it's running.".to_owned()
            } else {
                error.to_string()
            }
        }
    }
}
