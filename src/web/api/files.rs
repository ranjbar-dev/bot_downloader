//! Downloads that are still on disk.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use serde_json::{Value, json};

use super::Answer;
use crate::app::App;
use crate::store::FileEntry;
use crate::web::Failure;
use crate::web::auth::Admin;

pub async fn list(State(app): State<Arc<App>>, _: Admin) -> Answer<Vec<FileEntry>> {
    let mut files = app.db.files().await?;
    files.reverse();
    Ok(Json(files))
}

pub async fn remove(State(app): State<Arc<App>>, _: Admin, Path(key): Path<String>) -> Answer<Value> {
    if app.db.file(key.clone()).await?.is_none() {
        return Err(Failure::missing("These files are already gone."));
    }
    if !app.cache.remove_if_idle(&key).await {
        return Err(Failure::conflict("These files are being sent right now. Try again in a moment."));
    }
    Ok(Json(json!({})))
}

pub async fn remove_all(State(app): State<Arc<App>>, _: Admin) -> Answer<Value> {
    let (mut removed, mut busy) = (0, 0);
    for file in app.db.files().await? {
        if app.cache.remove_if_idle(&file.key).await {
            removed += 1;
        } else {
            busy += 1;
        }
    }
    Ok(Json(json!({"removed": removed, "busy": busy})))
}
