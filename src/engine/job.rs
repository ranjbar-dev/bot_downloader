//! One job from start to end: get the files, make the links, send everything.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tracing::{error, info, warn};

use super::progress::StatusMessage;
use super::{Phase, Progress, Running};
use crate::app::App;
use crate::bot::{Delivery, send, text};
use crate::cache::{dir_size, share_with_group};
use crate::media::{self, MediaKind, readable_name};
use crate::platform::{self, ErrorKind, FetchError, Fetched, Request, WebClient};
use crate::settings::{Settings, megabytes};
use crate::store::{DbError, FileEntry, FileItem, JobRow, JobSource, JobState, Outcome};
use crate::telegram::ApiError;
use crate::util::{human_bytes, now};

/// A job that keeps taking the program down with it must not do so forever.
const MOST_ATTEMPTS: u32 = 3;
/// Below this, a running download is stopped before the disk is really full.
const EMERGENCY_SPACE: u64 = 1 << 30;
const DISK_CHECK_EVERY: Duration = Duration::from_secs(5);
/// How long an upload may go on when the program is asked to stop.
const FINISH_UPLOAD: Duration = Duration::from_secs(20);

pub enum Problem {
    Fetch(FetchError),
    TimeLimit(u32),
    DiskFull,
    TooManyAttempts,
    /// The user blocked the bot or left Telegram.
    Person(ApiError),
    Internal(anyhow::Error),
}

impl From<FetchError> for Problem {
    fn from(error: FetchError) -> Self {
        Self::Fetch(error)
    }
}

impl From<DbError> for Problem {
    fn from(error: DbError) -> Self {
        Self::Internal(error.into())
    }
}

impl From<anyhow::Error> for Problem {
    fn from(error: anyhow::Error) -> Self {
        Self::Internal(error)
    }
}

impl From<std::io::Error> for Problem {
    fn from(error: std::io::Error) -> Self {
        Self::Internal(error.into())
    }
}

impl Problem {
    /// Group and details for the dashboard.
    fn describe(&self) -> (&'static str, String) {
        match self {
            Self::Fetch(error) => (error.kind.as_str(), error.detail.clone()),
            Self::TimeLimit(minutes) => ("timeout", format!("stopped after {minutes} minutes")),
            Self::DiskFull => ("disk", "not enough free disk space".to_owned()),
            Self::TooManyAttempts => ("interrupted", "the program was interrupted during every attempt".to_owned()),
            Self::Person(error) => ("person", error.to_string()),
            Self::Internal(error) => ("internal", format!("{error:#}")),
        }
    }

    /// What the user reads.
    fn message(&self, settings: &Settings) -> String {
        match self {
            Self::Fetch(error) if error.kind == ErrorKind::TooLarge => text::too_large(megabytes(settings.max_file_mb)),
            Self::Fetch(error) if error.kind == ErrorKind::Blocked => text::SITE_REFUSES.to_owned(),
            Self::Fetch(error) if error.kind == ErrorKind::List => text::WHOLE_LIST.to_owned(),
            Self::Fetch(_) => text::DOWNLOAD_FAILED.to_owned(),
            Self::TimeLimit(_) => text::TOOK_TOO_LONG.to_owned(),
            Self::DiskFull => text::DISK_FULL.to_owned(),
            Self::TooManyAttempts | Self::Internal(_) | Self::Person(_) => text::INTERNAL_PROBLEM.to_owned(),
        }
    }
}

enum End {
    Finished(Outcome),
    Failed(Problem),
    Cancelled,
    /// The program is stopping; the job goes back into the queue.
    Interrupted,
}

pub async fn run(app: &Arc<App>, job: JobRow, running: &Running) {
    let status = match (job.chat_id, job.status_message_id) {
        (Some(chat_id), Some(message_id)) => {
            Some(StatusMessage::follow(app.telegram.clone(), chat_id, message_id, running.progress.clone()))
        }
        _ => None,
    };
    let end = supervise(app, &job, running).await;
    if let Some(status) = status {
        status.stop().await;
    }

    let result = match end {
        End::Finished(outcome) => {
            info!(
                job = job.id,
                site = job.provider,
                files = outcome.file_count,
                size = human_bytes(outcome.bytes.unsigned_abs()),
                "done"
            );
            app.telegram.remove_status(&job).await;
            app.db.finish_job(job.id, JobState::Done, outcome, now()).await
        }
        End::Failed(problem) => {
            let (kind, detail) = problem.describe();
            if matches!(problem, Problem::Internal(_)) {
                error!(job = job.id, site = job.provider, url = job.url, detail, "job failed");
            } else {
                warn!(job = job.id, site = job.provider, url = job.url, kind, detail, "job failed");
            }
            discard_partial(app, &job).await;
            app.telegram.replace_status(&job, &problem.message(&app.settings.get())).await;
            let outcome = Outcome { error: Some((kind.to_owned(), detail)), ..Outcome::default() };
            app.db.finish_job(job.id, JobState::Failed, outcome, now()).await
        }
        End::Cancelled => {
            info!(job = job.id, "cancelled");
            discard_partial(app, &job).await;
            app.telegram.replace_status(&job, text::CANCELLED).await;
            app.db.finish_job(job.id, JobState::Cancelled, Outcome::default(), now()).await
        }
        End::Interrupted => app.db.requeue_job(job.id).await,
    };
    if let Err(error) = result {
        error!(job = job.id, %error, "can't save how a job ended");
    }
    let limit = megabytes(app.settings.get().cache_max_mb);
    if let Err(error) = app.cache.enforce_limit(limit).await {
        error!(%error, "can't tidy up the disk");
    }
}

/// Runs the job until it ends, is cancelled, or the program stops. Dropping the
/// work also ends all of its helper programs.
async fn supervise(app: &Arc<App>, job: &JobRow, running: &Running) -> End {
    if job.attempts > MOST_ATTEMPTS {
        return End::Failed(Problem::TooManyAttempts);
    }
    let work = work(app, job, &running.progress);
    tokio::pin!(work);
    let result = tokio::select! {
        result = &mut work => result,
        () = running.cancel.cancelled() => return End::Cancelled,
        () = app.shutdown.cancelled() => {
            // Cutting off an upload near its end would send the file twice.
            if running.progress.snapshot().phase != Phase::Uploading {
                return End::Interrupted;
            }
            match tokio::time::timeout(FINISH_UPLOAD, &mut work).await {
                Ok(result) => result,
                Err(_) => return End::Interrupted,
            }
        }
    };
    match result {
        Ok(outcome) => End::Finished(outcome),
        Err(problem) => End::Failed(problem),
    }
}

async fn work(app: &Arc<App>, job: &JobRow, progress: &Arc<Progress>) -> Result<Outcome, Problem> {
    progress.enter(Phase::Downloading);
    let lock = app.cache.lock(&job.file_key);
    let alone = lock.write_owned().await;
    let (entry, from_disk) = match app.cache.lookup(&job.file_key, now()).await? {
        Some(entry) => (entry, true),
        None => (download(app, job, progress).await?, false),
    };
    // From here on others may send the same files too, but nobody deletes them.
    let _shared = alone.downgrade();

    let mut outcome = Outcome {
        error: None,
        title: entry.title.clone(),
        file_count: u32::try_from(entry.items.len()).unwrap_or(u32::MAX),
        bytes: i64::try_from(entry.bytes).unwrap_or(i64::MAX),
        from_disk,
    };
    app.db.drop_links(job.id).await?;
    let links = app.links.issue(job.id, &entry).await?;
    if job.source == JobSource::Telegram && !job.delivered {
        progress.enter(Phase::Uploading);
        let session = app.telegram.wait_for_session().await;
        match send::deliver(app, &session, job, &entry, &links).await {
            Delivery::Complete => {}
            Delivery::LinkOnly(reason) => outcome.error = Some(("telegram".to_owned(), reason)),
            Delivery::Unreachable(error) => {
                if let Some(user_id) = job.user_id {
                    app.db.set_unreachable(user_id).await?;
                }
                app.db.drop_links(job.id).await?;
                return Err(Problem::Person(error));
            }
        }
        app.db.mark_delivered(job.id).await?;
    }
    // The promised time starts when the user has the link, not before a long
    // upload.
    app.links.restart(job.id, &entry.key).await?;
    Ok(outcome)
}

async fn download(app: &Arc<App>, job: &JobRow, progress: &Arc<Progress>) -> Result<FileEntry, Problem> {
    let settings = app.settings.get();
    if app.cache.free_space() < megabytes(settings.min_free_mb) {
        return Err(Problem::DiskFull);
    }
    let site = platform::by_name(&job.provider)
        .ok_or_else(|| FetchError::new(ErrorKind::Unsupported, "this site is no longer supported"))?;
    platform::check_public(&job.url).await?;

    let proxy = settings.proxy_for(site.access_name()).map(str::to_owned);
    let work_dir = WorkDir::create(&app.config.work_dir().join(job.id.to_string()))?;
    let dir = app.cache.prepare(&job.file_key).await?;
    let report = progress.clone();
    let request = Request {
        url: job.url.clone(),
        quality: job.quality.clone(),
        dir: dir.clone(),
        work_dir: work_dir.path.clone(),
        ytdlp: app.config.ytdlp(),
        ytdlp_cache: app.config.data_dir.join("yt-dlp-cache"),
        web: WebClient::new(proxy.as_deref()).map_err(|error| anyhow::anyhow!("web client: {error}"))?,
        cookies: app.cookies.copy_for_job(site.access_name(), &work_dir.path).await?,
        proxy_renew_url: app.config.proxy_renew_url.clone().filter(|_| proxy.is_some()),
        proxy,
        items: site.items(),
        telegram_limit: app.telegram_limit(&settings),
        size_limit: megabytes(settings.max_file_mb),
        progress: Arc::new(move |transfer| report.transferred(transfer)),
    };

    let minutes = settings.job_timeout_minutes;
    let time_limit = Duration::from_secs(u64::from(minutes) * 60);
    let fetched = tokio::select! {
        result = tokio::time::timeout(time_limit, site.fetch(&request)) => match result {
            Ok(files) => files?,
            Err(_) => return Err(Problem::TimeLimit(minutes)),
        },
        problem = watch_disk(app, &dir, request.size_limit) => return Err(problem),
    };

    progress.enter(Phase::Processing);
    let items = keep_files(site.name, fetched, request.size_limit).await?;
    share_with_group(&dir, 0o2750).await?;
    let created_at = now();
    let entry = FileEntry {
        key: job.file_key.clone(),
        url: job.url.clone(),
        provider: job.provider.clone(),
        title: items.iter().find_map(|item| item.title.clone()),
        bytes: items.iter().map(|item| item.bytes).sum(),
        items,
        created_at,
        expires_at: created_at + settings.link_seconds(),
    };
    app.db.save_file(entry.clone()).await?;
    Ok(entry)
}

/// Some sites don't say how big a video is, so this keeps an eye on the disk.
/// Only returns if the download has to stop.
async fn watch_disk(app: &App, dir: &Path, size_limit: u64) -> Problem {
    loop {
        tokio::time::sleep(DISK_CHECK_EVERY).await;
        if app.cache.free_space() < EMERGENCY_SPACE {
            return Problem::DiskFull;
        }
        // Joining picture and sound briefly needs room for both twice.
        if dir_size(dir).await > size_limit.saturating_mul(5) / 2 {
            return Problem::Fetch(FetchError::new(
                ErrorKind::TooLarge,
                format!("the download grew beyond {}", human_bytes(size_limit)),
            ));
        }
    }
}

/// Prepares downloaded files for sending and notes everything about them.
async fn keep_files(site: &str, fetched: Vec<Fetched>, size_limit: u64) -> Result<Vec<FileItem>, Problem> {
    let mut items = Vec::with_capacity(fetched.len());
    for (index, file) in fetched.into_iter().enumerate() {
        media::make_streamable(&file.path).await;
        let bytes = tokio::fs::metadata(&file.path).await?.len();
        if bytes == 0 {
            return Err(FetchError::new(ErrorKind::Other, "the site sent an empty file").into());
        }
        if bytes > size_limit {
            return Err(FetchError::new(ErrorKind::TooLarge, format!("the file has {}", human_bytes(bytes))).into());
        }
        let kind = file.kind();
        let details = if kind == MediaKind::Photo { media::Details::default() } else { media::probe(&file.path).await };
        let duration = details.duration.or(file.duration);
        let mut thumb = None;
        if kind == MediaKind::Video {
            let name = format!(".thumb-{index}.jpg");
            let target = file.path.with_file_name(&name);
            if media::make_thumbnail(&file.path, &target, duration).await {
                share_with_group(&target, 0o640).await?;
                thumb = Some(name);
            }
        }
        share_with_group(&file.path, 0o640).await?;
        items.push(describe(site, file, bytes, details, duration, thumb));
    }
    let mut names: Vec<_> = items.iter().map(|item| item.name.clone()).collect();
    media::make_unique(&mut names);
    for (item, name) in items.iter_mut().zip(names) {
        item.name = name;
    }
    Ok(items)
}

fn describe(
    site: &str,
    file: Fetched,
    bytes: u64,
    details: media::Details,
    duration: Option<u32>,
    thumb: Option<String>,
) -> FileItem {
    let part =
        |part: Option<&std::ffi::OsStr>| part.map(|part| part.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = part(file.path.file_stem());
    let extension = part(file.path.extension());
    // "001-abc" on disk; the number means nothing to people.
    let id = stem.split_once('-').map_or(stem.as_str(), |(_, id)| id);
    FileItem {
        name: readable_name(file.title.as_deref(), &format!("{site}-{id}"), &extension),
        kind: file.kind(),
        file: part(file.path.file_name()),
        bytes,
        width: details.width.or(file.width),
        height: details.height.or(file.height),
        duration,
        thumb,
        title: file.title.as_deref().and_then(media::clean_title),
        performer: file.performer,
        caption: file.caption,
    }
}

/// Removes what a failed download left behind.
async fn discard_partial(app: &App, job: &JobRow) {
    if matches!(app.db.file(job.file_key.clone()).await, Ok(None)) {
        app.cache.remove_if_idle(&job.file_key).await;
    }
}

/// Scratch directory that disappears together with the download.
struct WorkDir {
    path: PathBuf,
}

impl WorkDir {
    fn create(path: &Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(path)?;
        Ok(Self { path: path.to_owned() })
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let path = std::mem::take(&mut self.path);
        let remove = move || {
            if let Err(error) = std::fs::remove_dir_all(&path) {
                warn!(%error, "can't remove a scratch directory");
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(remove)),
            Err(_) => remove(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_files_for_people() {
        let file = Fetched { title: Some("My: video".into()), ..Fetched::at("/c/001-abc.mp4") };
        let details = media::Details { width: Some(1), height: Some(2), duration: None };
        let item = describe("x", file, 9, details, Some(3), None);
        assert_eq!((item.file.as_str(), item.name.as_str()), ("001-abc.mp4", "My video.mp4"));
        assert_eq!((item.width, item.duration, item.kind), (Some(1), Some(3), MediaKind::Video));
        let item = describe("x", Fetched::at("/c/001-abc.mp4"), 9, media::Details::default(), None, None);
        assert_eq!(item.name, "x-abc.mp4");
        let item = describe("instagram", Fetched::at("/c/avatar.jpg"), 9, media::Details::default(), None, None);
        assert_eq!(item.name, "instagram-avatar.jpg");
    }

    #[test]
    fn users_read_plain_words() {
        let settings = Settings::default();
        let too_large = Problem::Fetch(FetchError::new(ErrorKind::TooLarge, "x"));
        assert_eq!(too_large.message(&settings), "❌ This file is larger than the 8 GB limit.");
        let private = Problem::Fetch(FetchError::new(ErrorKind::LoginNeeded, "private"));
        assert_eq!(private.message(&settings), text::DOWNLOAD_FAILED);
        let blocked = Problem::Fetch(FetchError::new(ErrorKind::Blocked, "HTTP Error 403"));
        assert_eq!(blocked.message(&settings), text::SITE_REFUSES);
        assert_eq!(blocked.describe(), ("blocked", "HTTP Error 403".to_owned()));
        assert_eq!(Problem::TimeLimit(5).describe().1, "stopped after 5 minutes");
    }
}
