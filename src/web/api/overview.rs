use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Query, State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Answer;
use crate::app::App;
use crate::platform;
use crate::settings::megabytes;
use crate::store::NameCount;
use crate::util::now;
use crate::web::Failure;
use crate::web::auth::Admin;

const DAY: i64 = 86_400;

#[derive(Deserialize)]
pub struct Range {
    #[serde(default = "month")]
    days: i64,
    /// The browser's distance from UTC in seconds, so days start at midnight.
    #[serde(default)]
    offset: i64,
}

const fn month() -> i64 {
    30
}

pub async fn overview(State(app): State<Arc<App>>, _: Admin, Query(range): Query<Range>) -> Answer<Value> {
    let days = range.days.clamp(1, 365);
    let offset = range.offset.clamp(-DAY, DAY);
    let now = now();
    let today = (now + offset).div_euclid(DAY) * DAY - offset;
    let since = today - (days - 1) * DAY;
    let label = |rows: Vec<NameCount>| -> Vec<Value> {
        rows.into_iter()
            .map(|row| {
                let label = platform::by_name(&row.name).map_or(row.name.clone(), |site| site.label.to_owned());
                json!({"name": row.name, "label": label, "count": row.count, "failed": row.failed})
            })
            .collect()
    };
    let db = &app.db;
    let (health, storage) = tokio::join!(health(&app), storage(&app));
    Ok(Json(json!({
        "health": health,
        "storage": storage?,
        "today": db.totals(today, now + 1).await?,
        "yesterday": db.totals(today - DAY, today).await?,
        "period": db.totals(since, now + 1).await?,
        "before": db.totals(since - days * DAY, since).await?,
        "per_day": db.per_day(since, offset).await?,
        "per_site": label(db.per_site(since).await?),
        "errors": db.top_errors(since).await?,
        "users": db.user_count().await?,
    })))
}

#[derive(Serialize)]
struct Storage {
    /// Room taken by downloads, and the most they may take.
    downloads: u64,
    count: usize,
    limit: u64,
    free: Option<u64>,
    total: Option<u64>,
    min_free: u64,
}

async fn storage(app: &App) -> Result<Storage, Failure> {
    let files = app.db.files().await?;
    let settings = app.settings.get();
    let disk = app.cache.disk();
    Ok(Storage {
        downloads: files.iter().map(|file| file.bytes).sum(),
        count: files.len(),
        limit: megabytes(settings.cache_max_mb),
        free: disk.map(|(free, _)| free),
        total: disk.map(|(_, total)| total),
        min_free: megabytes(settings.min_free_mb),
    })
}

/// The state of everything the bot depends on.
pub async fn health(app: &App) -> Value {
    let settings = app.settings.get();
    json!({
        "bot": app.telegram.status(),
        "server": server(app).await,
        "ytdlp": app.ytdlp.status(),
        "running": app.engine.running_count(),
        "waiting": app.db.waiting_count().await.unwrap_or(0),
        "workers": settings.workers,
        "started_at": app.started_at,
        "version": env!("CARGO_PKG_VERSION"),
    })
}

/// Asks the Bot API server for anything at all; any answer means it's up.
async fn server(app: &App) -> Value {
    static CLIENT: std::sync::LazyLock<Option<reqwest::Client>> =
        std::sync::LazyLock::new(|| reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(3)).build().ok());
    let started = Instant::now();
    let up = match CLIENT.as_ref() {
        Some(client) => client.get(&app.config.bot_api_url).send().await.is_ok(),
        None => false,
    };
    json!({
        "local": app.config.bot_api_is_local(),
        "up": up,
        "milliseconds": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    })
}
