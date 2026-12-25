//! Sends a message to everyone who has used the bot, slowly enough for
//! Telegram, and continues where it left off after a restart.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;
use tracing::{debug, error, info};

use crate::app::App;
use crate::bot::Session;
use crate::store::{BroadcastRow, BroadcastState, DbResult};
use crate::telegram::SendOptions;
use crate::util::now;

const PAGE: u32 = 100;

#[derive(Default)]
pub struct Broadcaster {
    wake: Notify,
}

impl Broadcaster {
    pub async fn start(app: &App, text: String, html: bool) -> DbResult<i64> {
        let total = app.db.broadcast_audience().await?;
        let id = app.db.add_broadcast(text, html, total, now()).await?;
        app.broadcaster.wake.notify_one();
        Ok(id)
    }

    pub async fn run(app: Arc<App>) {
        while !app.shutdown.is_cancelled() {
            match app.db.active_broadcast().await {
                Ok(Some(broadcast)) => {
                    let session = tokio::select! {
                        () = app.shutdown.cancelled() => return,
                        session = app.telegram.wait_for_session() => session,
                    };
                    if let Err(error) = deliver(&app, &session, broadcast).await {
                        error!(%error, "a broadcast was interrupted");
                        tokio::time::sleep(Duration::from_secs(10)).await;
                    }
                }
                Ok(None) => tokio::select! {
                    () = app.shutdown.cancelled() => return,
                    () = app.broadcaster.wake.notified() => {}
                },
                Err(error) => {
                    error!(%error, "can't read broadcasts");
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            }
        }
    }
}

async fn deliver(app: &App, session: &Session, broadcast: BroadcastRow) -> DbResult<()> {
    let options = SendOptions { html: broadcast.html, ..SendOptions::default() };
    let mut last = broadcast.last_user_id;
    loop {
        let people = app.db.broadcast_targets(last, PAGE).await?;
        if people.is_empty() {
            app.db.finish_broadcast(broadcast.id, BroadcastState::Done, now()).await?;
            info!(id = broadcast.id, "broadcast finished");
            return Ok(());
        }
        for user_id in people {
            let pause = Duration::from_secs(1) / app.settings.get().broadcast_per_second.max(1);
            tokio::select! {
                () = app.shutdown.cancelled() => return Ok(()),
                () = tokio::time::sleep(pause) => {}
            }
            // In a private chat, the chat has the same id as the person.
            let sent =
                app.telegram.flood.patiently(|| session.api.send_message(user_id, &broadcast.text, &options)).await;
            if let Err(error) = &sent {
                debug!(%error, "a broadcast didn't reach someone");
                if error.is_unreachable_person() {
                    app.db.set_unreachable(user_id).await?;
                }
            }
            last = user_id;
            if !app.db.count_broadcast(broadcast.id, user_id, sent.is_ok()).await? {
                info!(id = broadcast.id, "broadcast stopped");
                return Ok(());
            }
        }
    }
}
