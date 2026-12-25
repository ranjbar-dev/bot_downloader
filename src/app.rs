//! Everything the parts of the program share, and how they start and stop.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use tracing::{error, info};

use crate::bot::{Gate, RateLimiter, Telegram};
use crate::broadcast::Broadcaster;
use crate::cache::{Cache, share_with_group};
use crate::config::Config;
use crate::cookies::Cookies;
use crate::engine::Engine;
use crate::links::Links;
use crate::logs::LogBuffer;
use crate::settings::{Settings, SettingsStore, megabytes};
use crate::store::Db;
use crate::util::now;
use crate::web::auth::Auth;
use crate::ytdlp::YtDlp;
use crate::{maintenance, web};

pub struct App {
    pub config: Config,
    pub db: Db,
    pub settings: SettingsStore,
    pub cache: Cache,
    pub links: Links,
    pub cookies: Cookies,
    pub engine: Engine,
    pub telegram: Arc<Telegram>,
    pub gate: Gate,
    pub rate_limiter: RateLimiter,
    pub broadcaster: Broadcaster,
    pub ytdlp: YtDlp,
    pub auth: Auth,
    pub logs: LogBuffer,
    pub started_at: i64,
    pub shutdown: CancellationToken,
}

impl App {
    /// Opens the database and prepares the data directory.
    pub async fn open(config: Config, logs: LogBuffer) -> anyhow::Result<Arc<Self>> {
        prepare_dirs(&config).await?;
        let db = Db::open(&config.db_path()).context("can't open the database")?;
        let settings = SettingsStore::load(db.clone(), &config).await?;
        Ok(Arc::new(Self {
            cache: Cache::new(config.cache_dir(), db.clone()),
            links: Links::new(db.clone(), settings.clone(), config.public_url.clone()),
            cookies: Cookies::new(config.cookies_dir()),
            ytdlp: YtDlp::new(config.ytdlp())?,
            engine: Engine::default(),
            telegram: Arc::default(),
            gate: Gate::default(),
            rate_limiter: RateLimiter::default(),
            broadcaster: Broadcaster::default(),
            auth: Auth::default(),
            started_at: now(),
            shutdown: CancellationToken::new(),
            config,
            db,
            settings,
            logs,
        }))
    }

    /// The most Telegram takes: 2000 MB through our own server, 50 MB through
    /// the public one.
    pub fn telegram_limit(&self, settings: &Settings) -> u64 {
        let limit =
            if self.config.bot_api_is_local() { settings.telegram_max_mb } else { settings.telegram_max_mb.min(50) };
        megabytes(limit)
    }

    /// Runs until SIGTERM or Ctrl+C.
    pub async fn run(self: Arc<Self>) -> anyhow::Result<()> {
        let listener = TcpListener::bind(self.config.listen)
            .await
            .with_context(|| format!("can't listen on {}", self.config.listen))?;
        self.run_until(listener, async { shutdown_signal().await.context("can't wait for signals") }).await
    }

    /// Runs until `stop` is done, then winds down.
    pub async fn run_until(
        self: Arc<Self>,
        listener: TcpListener,
        stop: impl Future<Output = anyhow::Result<()>>,
    ) -> anyhow::Result<()> {
        info!(version = env!("CARGO_PKG_VERSION"), address = %self.config.listen, "igsave is starting");
        if let Err(error) = self.cache.sweep(now()).await {
            error!(%error, "can't tidy up old downloads");
        }

        let mut parts = JoinSet::new();
        parts.spawn(Engine::run(self.clone()));
        parts.spawn(Telegram::run(self.clone()));
        parts.spawn(Broadcaster::run(self.clone()));
        parts.spawn(maintenance::run(self.clone()));
        let mut server = tokio::spawn(web::serve(self.clone(), listener));

        let result = tokio::select! {
            stopped = stop => stopped,
            ended = &mut server => ended.context("the web server crashed").and_then(|result| result),
            // None of these ever ends by itself. Better to start over than to
            // go on without one of them.
            _ = parts.join_next() => Err(anyhow::anyhow!("a part of the program crashed")),
        };
        info!("stopping");
        self.shutdown.cancel();
        let wind_down = async {
            while parts.join_next().await.is_some() {}
            if !server.is_finished() {
                let _ = server.await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(35), wind_down).await;
        result
    }
}

/// The Bot API server only needs to get to the downloads. Everything else is
/// for this program alone.
async fn prepare_dirs(config: &Config) -> anyhow::Result<()> {
    let make = async |path: &std::path::Path, mode: u32| -> anyhow::Result<()> {
        let existed = path.is_dir();
        tokio::fs::create_dir_all(path).await.with_context(|| format!("can't create {}", path.display()))?;
        if !existed {
            share_with_group(path, mode).await?;
        }
        Ok(())
    };
    make(&config.data_dir, 0o750).await?;
    make(&config.cache_dir(), 0o2750).await?;
    make(&config.cookies_dir(), 0o700).await?;
    // Nothing in here survives a restart.
    let _ = tokio::fs::remove_dir_all(config.work_dir()).await;
    make(&config.work_dir(), 0o700).await?;
    if let Some(dir) = config.ytdlp().parent() {
        make(dir, 0o750).await?;
    }
    Ok(())
}

#[cfg(unix)]
async fn shutdown_signal() -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        _ = terminate.recv() => Ok(()),
        result = tokio::signal::ctrl_c() => result,
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() -> std::io::Result<()> {
    tokio::signal::ctrl_c().await
}
