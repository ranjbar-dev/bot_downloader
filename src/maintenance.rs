//! Regular chores: deleting expired files, trimming the history, keeping
//! yt-dlp current.

use std::sync::Arc;
use std::time::Duration;

use tracing::{error, info};

use crate::app::App;
use crate::settings::megabytes;
use crate::util::now;
use crate::web::auth;

const MINUTE: Duration = Duration::from_secs(60);
const DAY: i64 = 86_400;

pub async fn run(app: Arc<App>) {
    let settings = app.settings.get();
    app.ytdlp.prepare(settings.ytdlp_nightly).await;

    let mut clock = tokio::time::interval(MINUTE);
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut minutes: u64 = 0;
    loop {
        tokio::select! {
            () = app.shutdown.cancelled() => return,
            _ = clock.tick() => {}
        }
        if let Err(error) = every_minute(&app).await {
            error!(error = format!("{error:#}"), "can't delete expired files");
        }
        if minutes.is_multiple_of(60)
            && let Err(error) = every_hour(&app).await
        {
            error!(error = format!("{error:#}"), "hourly clean-up failed");
        }
        minutes += 1;
    }
}

async fn every_minute(app: &App) -> anyhow::Result<()> {
    app.cache.sweep(now()).await?;
    app.cache.enforce_limit(megabytes(app.settings.get().cache_max_mb)).await
}

async fn every_hour(app: &App) -> anyhow::Result<()> {
    let settings = app.settings.get();
    app.rate_limiter.tidy(Duration::from_secs(u64::from(settings.rate_limit_minutes) * 60));
    let removed = app.db.prune_history(now() - i64::from(settings.history_days) * DAY).await?;
    if removed > 0 {
        info!(removed, "removed old entries from the history");
    }
    auth::prune(app).await?;

    let due = app.ytdlp.status().checked_at.unwrap_or(app.started_at) + DAY <= now();
    if settings.ytdlp_auto_update && due {
        app.ytdlp.update(settings.ytdlp_nightly).await;
    }
    Ok(())
}
