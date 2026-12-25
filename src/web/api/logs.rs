use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use serde::Deserialize;

use super::Answer;
use crate::app::App;
use crate::logs::LogLine;
use crate::web::auth::Admin;

#[derive(Deserialize)]
pub struct After {
    #[serde(default)]
    after: u64,
}

pub async fn lines(State(app): State<Arc<App>>, _: Admin, Query(after): Query<After>) -> Answer<Vec<LogLine>> {
    Ok(Json(app.logs.after(after.after)))
}
