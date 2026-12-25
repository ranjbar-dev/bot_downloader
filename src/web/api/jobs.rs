//! The queue, the history of downloads, and their links.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Answer, PAGE, Page};
use crate::app::App;
use crate::engine::{Engine, OpenJob};
use crate::platform;
use crate::store::{JobFilter, JobRow, LinkRow};
use crate::util::now;
use crate::web::auth::Admin;
use crate::web::{Failure, Input};

pub async fn queue(State(app): State<Arc<App>>, _: Admin) -> Answer<Vec<OpenJob>> {
    Ok(Json(Engine::open_jobs(&app).await?))
}

pub async fn list(
    State(app): State<Arc<App>>,
    _: Admin,
    Query(filter): Query<JobFilter>,
    Query(page): Query<Page>,
) -> Answer<Value> {
    let (rows, total) = app.db.jobs(filter, PAGE, page.offset()).await?;
    Ok(Json(json!({"rows": rows, "total": total, "size": PAGE})))
}

#[derive(Serialize)]
struct Link {
    #[serde(flatten)]
    link: LinkRow,
    address: String,
    works: bool,
}

async fn job_or_missing(app: &App, id: i64) -> Result<JobRow, Failure> {
    app.db.job(id).await?.ok_or_else(|| Failure::missing("That download is no longer in the history."))
}

pub async fn detail(State(app): State<Arc<App>>, _: Admin, Path(id): Path<i64>) -> Answer<Value> {
    let job = job_or_missing(&app, id).await?;
    let links: Vec<_> = app
        .db
        .job_links(id)
        .await?
        .into_iter()
        .map(|link| Link { address: app.links.address_of(&link), works: link.works(now()), link })
        .collect();
    let on_disk = app.cache.lookup(&job.file_key, now()).await?.is_some();
    Ok(Json(json!({"job": job, "links": links, "on_disk": on_disk})))
}

#[derive(Deserialize)]
pub struct NewLink {
    url: String,
}

/// The "New link" box: any address yt-dlp can handle, not just the bot's sites.
pub async fn add(State(app): State<Arc<App>>, _: Admin, Input(new): Input<NewLink>) -> Answer<Value> {
    let url = new.url.trim();
    if url.contains(char::is_whitespace) || !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(Failure::on_field("url", "Paste one full link, starting with https://."));
    }
    let site = platform::find(url).unwrap_or(&platform::OTHER);
    platform::check_public(url)
        .await
        .map_err(|error| Failure::on_field("url", format!("This link can't be used: {error}.")))?;
    let job = Engine::accept_from_admin(&app, url, site)
        .await?
        .ok_or_else(|| Failure::conflict("This link is already being downloaded."))?;
    Ok(Json(json!({"id": job.id})))
}

pub async fn cancel(State(app): State<Arc<App>>, _: Admin, Path(id): Path<i64>) -> Answer<Value> {
    if Engine::cancel(&app, id).await? {
        Ok(Json(json!({})))
    } else {
        Err(Failure::conflict("This download has already ended."))
    }
}

pub async fn retry(State(app): State<Arc<App>>, _: Admin, Path(id): Path<i64>) -> Answer<Value> {
    if Engine::retry(&app, id).await? {
        Ok(Json(json!({})))
    } else {
        Err(Failure::conflict("Only failed or cancelled downloads can be tried again."))
    }
}

/// Fresh links for files that are still on disk.
pub async fn new_links(State(app): State<Arc<App>>, _: Admin, Path(id): Path<i64>) -> Answer<Value> {
    let job = job_or_missing(&app, id).await?;
    let lock = app.cache.lock(&job.file_key);
    let _shared = lock.read().await;
    let entry = app
        .cache
        .lookup(&job.file_key, now())
        .await?
        .ok_or_else(|| Failure::conflict("The files are no longer on disk."))?;
    app.links.issue(id, &entry).await?;
    Ok(Json(json!({})))
}

pub async fn revoke_link(State(app): State<Arc<App>>, _: Admin, Path(id): Path<i64>) -> Answer<Value> {
    app.db.revoke_link(id, now()).await?;
    Ok(Json(json!({})))
}
