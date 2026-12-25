//! What a running job is doing right now, and the message that shows it to the
//! user.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tokio_util::sync::CancellationToken;
use tracing::debug;

use crate::bot::Telegram;
use crate::platform::Transfer;
use crate::util::random_below;

/// Telegram limits how often a message may change.
const EDIT_EVERY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Queued,
    Downloading,
    Processing,
    Uploading,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Snapshot {
    pub phase: Phase,
    #[serde(flatten)]
    pub transfer: Transfer,
}

#[derive(Default)]
pub struct Progress {
    state: Mutex<Snapshot>,
}

impl Progress {
    fn state(&self) -> MutexGuard<'_, Snapshot> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn snapshot(&self) -> Snapshot {
        *self.state()
    }

    pub fn enter(&self, phase: Phase) {
        let mut state = self.state();
        state.phase = phase;
        state.transfer = Transfer { percent: if phase == Phase::Uploading { 5 } else { 0 }, ..Transfer::default() };
    }

    /// Picture and sound often arrive one after the other and each count from
    /// zero; the percentage people see never goes backwards.
    pub fn transferred(&self, transfer: Transfer) {
        let mut state = self.state();
        let percent = transfer.percent.max(state.transfer.percent);
        state.phase = Phase::Downloading;
        state.transfer = Transfer { percent, ..transfer };
    }

    /// Telegram doesn't say how far an upload is, so this is an estimate that
    /// stops short of the end.
    fn guess_upload(&self) {
        let mut state = self.state();
        if state.phase == Phase::Uploading && state.transfer.percent < 90 {
            let step = 8 + u8::try_from(random_below(13)).unwrap_or(0);
            state.transfer.percent = (state.transfer.percent + step).min(90);
        }
    }
}

pub fn status_text(state: Snapshot) -> String {
    match (state.phase, state.transfer.percent) {
        (Phase::Queued, _) => "🚦 In queue...".to_owned(),
        (Phase::Downloading, 0) => "⬇️ Downloading...".to_owned(),
        (Phase::Downloading, percent) => format!("⬇️ Downloading {percent}%"),
        (Phase::Processing, _) => "⚙️ Processing the downloaded media...".to_owned(),
        (Phase::Uploading, percent) => format!("📤 Uploading to Telegram... {percent}%"),
    }
}

/// Keeps a job's message in the chat up to date until it's stopped.
pub struct StatusMessage {
    stop: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl StatusMessage {
    /// `message_id` already shows the "In queue" text.
    pub fn follow(telegram: Arc<Telegram>, chat_id: i64, message_id: i64, progress: Arc<Progress>) -> Self {
        let stop = CancellationToken::new();
        let stopped = stop.clone();
        let task = tokio::spawn(async move {
            let mut shown = status_text(Snapshot::default());
            let mut clock = tokio::time::interval(EDIT_EVERY);
            clock.tick().await;
            loop {
                tokio::select! {
                    () = stopped.cancelled() => return,
                    _ = clock.tick() => {}
                }
                // Leave Telegram's patience to the messages that matter.
                if telegram.flood.active() {
                    continue;
                }
                progress.guess_upload();
                let text = status_text(progress.snapshot());
                let Some(session) = telegram.session().filter(|_| text != shown) else {
                    continue;
                };
                match session.api.edit_message(chat_id, message_id, &text).await {
                    Ok(()) => shown = text,
                    // The user deleted the message; there's nothing left to update.
                    Err(error) if error.is_message_gone() || error.is_unreachable_person() => return,
                    Err(error) => {
                        telegram.flood.note(&error);
                        debug!(%error, "couldn't update a progress message");
                    }
                }
            }
        });
        Self { stop, task: Some(task) }
    }

    /// Stops and waits, so that no late update overwrites a final message.
    pub async fn stop(mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for StatusMessage {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(phase: Phase, percent: u8) -> String {
        status_text(Snapshot { phase, transfer: Transfer { percent, ..Transfer::default() } })
    }

    #[test]
    fn texts() {
        assert_eq!(text(Phase::Queued, 0), "🚦 In queue...");
        assert_eq!(text(Phase::Downloading, 0), "⬇️ Downloading...");
        assert_eq!(text(Phase::Downloading, 50), "⬇️ Downloading 50%");
        assert_eq!(text(Phase::Downloading, 100), "⬇️ Downloading 100%");
        assert_eq!(text(Phase::Processing, 100), "⚙️ Processing the downloaded media...");
        assert_eq!(text(Phase::Uploading, 30), "📤 Uploading to Telegram... 30%");
    }

    #[test]
    fn the_percentage_never_goes_back() {
        let progress = Progress::default();
        progress.enter(Phase::Downloading);
        for percent in [40, 100, 3] {
            progress.transferred(Transfer { percent, ..Transfer::default() });
        }
        assert_eq!(progress.snapshot().transfer.percent, 100);
        progress.enter(Phase::Uploading);
        for _ in 0..50 {
            progress.guess_upload();
        }
        assert_eq!(progress.snapshot().transfer.percent, 90);
    }
}
