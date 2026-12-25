//! The download queue.
//!
//! Waiting jobs live in the database, running ones additionally as a task here.
//! Jobs start in the order they came in, a few at a time.

mod job;
mod progress;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::{error, info, warn};

pub use progress::{Phase, Progress, Snapshot};

use crate::app::App;
use crate::bot::{Session, text};
use crate::cache::key_for;
use crate::platform::Site;
use crate::store::{DbResult, JobRow, JobSource, JobState, NewJob, Outcome};
use crate::telegram::SendOptions;
use crate::util::now;

/// How long running jobs may take to wind down when the program stops.
const WIND_DOWN: Duration = Duration::from_secs(25);

#[derive(Default)]
pub struct Engine {
    running: Mutex<HashMap<i64, Arc<Running>>>,
    wake: Notify,
    tasks: TaskTracker,
}

pub struct Running {
    pub cancel: CancellationToken,
    pub progress: Arc<Progress>,
}

/// A job in the queue view of the dashboard.
#[derive(Serialize)]
pub struct OpenJob {
    #[serde(flatten)]
    pub job: JobRow,
    pub progress: Option<Snapshot>,
}

/// Where a request came from.
pub struct Origin {
    pub user_id: i64,
    pub chat_id: i64,
    pub message_id: i64,
}

impl Engine {
    fn running(&self) -> MutexGuard<'_, HashMap<i64, Arc<Running>>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn running_count(&self) -> usize {
        self.running().len()
    }

    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Starts waiting jobs until the program shuts down.
    pub async fn run(app: Arc<App>) {
        match app.db.requeue_interrupted().await {
            Ok(0) => {}
            Ok(count) => info!(count, "continuing downloads that were interrupted"),
            Err(error) => error!(%error, "can't restore the queue"),
        }
        let mut settings = app.settings.subscribe();
        loop {
            let workers = settings.borrow_and_update().workers as usize;
            while app.engine.running_count() < workers && !app.shutdown.is_cancelled() {
                match app.db.claim_job(now()).await {
                    Ok(Some(job)) => app.engine.start(&app, job),
                    Ok(None) => break,
                    Err(error) => {
                        error!(%error, "can't read the queue");
                        break;
                    }
                }
            }
            tokio::select! {
                () = app.shutdown.cancelled() => break,
                () = app.engine.wake.notified() => {}
                _ = settings.changed() => {}
                // Safety net, should a wake-up ever get lost.
                () = tokio::time::sleep(Duration::from_secs(30)) => {}
            }
        }
        app.engine.tasks.close();
        if tokio::time::timeout(WIND_DOWN, app.engine.tasks.wait()).await.is_err() {
            warn!("some downloads didn't stop in time; they start over next time");
        }
    }

    fn start(&self, app: &Arc<App>, job: JobRow) {
        let running = Arc::new(Running { cancel: CancellationToken::new(), progress: Arc::default() });
        let id = job.id;
        self.running().insert(id, running.clone());
        let app = app.clone();
        self.tasks.spawn(async move {
            // In a task of its own, so that a crash can't block the queue.
            let work = tokio::spawn({
                let app = app.clone();
                async move { job::run(&app, job, &running).await }
            });
            if let Err(crash) = work.await {
                error!(job = id, %crash, "a job crashed");
                let outcome =
                    Outcome { error: Some(("internal".into(), "the job crashed".into())), ..Outcome::default() };
                if let Err(error) = app.db.finish_job(id, JobState::Failed, outcome, now()).await {
                    error!(job = id, %error, "can't save how a job ended");
                }
            }
            app.engine.running().remove(&id);
            app.engine.wake();
        });
    }

    /// Takes a request from a chat: tells the user that it's in the queue and
    /// puts it there.
    pub async fn accept(app: &Arc<App>, session: &Session, origin: Origin, url: &str, site: &Site) -> DbResult<()> {
        if app.db.waiting_count().await? >= app.settings.get().queue_limit {
            app.telegram.say(session, origin.chat_id, text::BUSY, &SendOptions::default()).await;
            return Ok(());
        }
        let quality = site.quality(url);
        let job = NewJob {
            source: JobSource::Telegram,
            user_id: Some(origin.user_id),
            chat_id: Some(origin.chat_id),
            message_id: Some(origin.message_id),
            url: url.to_owned(),
            provider: site.name.to_owned(),
            quality: quality.to_owned(),
            file_key: key_for(url, quality),
        };
        // None: Telegram repeated a message that was already accepted.
        if let Some(job) = app.db.add_job(job, JobState::New, now()).await? {
            Self::announce(app, session, &job).await?;
        }
        Ok(())
    }

    /// Sends the "In queue" message that later shows the progress.
    pub async fn announce(app: &Arc<App>, session: &Session, job: &JobRow) -> DbResult<()> {
        let Some(chat_id) = job.chat_id else {
            app.db.queue_job(job.id, None).await?;
            app.engine.wake();
            return Ok(());
        };
        let queued = progress::status_text(Snapshot::default());
        let options = SendOptions::default();
        let sent = app.telegram.flood.patiently(|| session.api.send_message(chat_id, &queued, &options)).await;
        match sent {
            Ok(message_id) => {
                app.db.queue_job(job.id, Some(message_id)).await?;
                app.engine.wake();
            }
            Err(error) => {
                // If this message doesn't get through, the file won't either.
                warn!(job = job.id, %error, "dropped a request, its chat can't be reached");
                app.db.cancel_waiting(job.id, now()).await?;
            }
        }
        Ok(())
    }

    /// Requests that were accepted right before a restart.
    pub async fn announce_leftovers(app: &Arc<App>, session: &Session) {
        match app.db.unannounced_jobs().await {
            Ok(jobs) => {
                for job in jobs {
                    if let Err(error) = Self::announce(app, session, &job).await {
                        error!(%error, "can't continue a request");
                    }
                }
            }
            Err(error) => error!(%error, "can't read the queue"),
        }
    }

    /// Takes a link from the dashboard; the result is only a direct link.
    pub async fn accept_from_admin(app: &Arc<App>, url: &str, site: &Site) -> DbResult<Option<JobRow>> {
        let quality = site.quality(url);
        let job = NewJob {
            source: JobSource::Admin,
            user_id: None,
            chat_id: None,
            message_id: None,
            url: url.to_owned(),
            provider: site.name.to_owned(),
            quality: quality.to_owned(),
            file_key: key_for(url, quality),
        };
        let job = app.db.add_job(job, JobState::Queued, now()).await?;
        app.engine.wake();
        Ok(job)
    }

    /// Stops a job, whether it's running or still waiting.
    pub async fn cancel(app: &Arc<App>, id: i64) -> DbResult<bool> {
        if let Some(running) = app.engine.running().get(&id) {
            running.cancel.cancel();
            return Ok(true);
        }
        if !app.db.cancel_waiting(id, now()).await? {
            return Ok(false);
        }
        if let Some(job) = app.db.job(id).await? {
            app.telegram.replace_status(&job, text::CANCELLED).await;
        }
        Ok(true)
    }

    /// Runs a failed or cancelled job once more.
    pub async fn retry(app: &Arc<App>, id: i64) -> DbResult<bool> {
        if !app.db.retry_job(id).await? {
            return Ok(false);
        }
        if let Some(job) = app.db.job(id).await? {
            if let Some(session) = app.telegram.session().filter(|_| job.chat_id.is_some()) {
                Self::announce(app, &session, &job).await?;
            } else {
                app.db.queue_job(id, None).await?;
                app.engine.wake();
            }
        }
        Ok(true)
    }

    pub async fn open_jobs(app: &App) -> DbResult<Vec<OpenJob>> {
        let jobs = app.db.open_jobs().await?;
        let running = app.engine.running();
        Ok(jobs
            .into_iter()
            .map(|job| OpenJob { progress: running.get(&job.id).map(|running| running.progress.snapshot()), job })
            .collect())
    }
}
