//! The dashboard's API. Everything except signing in needs a session, because
//! every handler takes an [`Admin`](super::auth::Admin).

mod events;
mod files;
mod jobs;
mod logs;
mod overview;
mod people;
mod session;
mod settings;

use std::sync::Arc;

use axum::Router;
use axum::routing::{delete, get, post, put};
use serde::Deserialize;

use super::Failure;
use crate::app::App;

pub type Answer<T> = Result<axum::Json<T>, Failure>;

/// Rows per page in long lists.
const PAGE: u32 = 50;

pub fn router() -> Router<Arc<App>> {
    Router::new()
        .route("/login", post(session::sign_in))
        .route("/logout", post(session::sign_out))
        .route("/me", get(session::me))
        .route("/password", post(session::change_password))
        .route("/overview", get(overview::overview))
        .route("/events", get(events::events))
        .route("/queue", get(jobs::queue))
        .route("/jobs", get(jobs::list).post(jobs::add))
        .route("/jobs/{id}", get(jobs::detail))
        .route("/jobs/{id}/cancel", post(jobs::cancel))
        .route("/jobs/{id}/retry", post(jobs::retry))
        .route("/jobs/{id}/links", post(jobs::new_links))
        .route("/links/{id}/revoke", post(jobs::revoke_link))
        .route("/files", get(files::list).delete(files::remove_all))
        .route("/files/{key}", delete(files::remove))
        .route("/users", get(people::list))
        .route("/users/{id}", get(people::detail))
        .route("/users/{id}/ban", post(people::ban).delete(people::unban))
        .route("/users/{id}/check", post(people::check_membership))
        .route("/users/{id}/message", post(people::message))
        .route("/broadcasts", get(people::broadcasts).post(people::start_broadcast))
        .route("/broadcasts/{id}/stop", post(people::stop_broadcast))
        .route("/settings", get(settings::get).put(settings::change))
        .route("/bot-token", put(settings::change_token))
        .route("/sites/{name}/cookies", put(settings::save_cookies).delete(settings::remove_cookies))
        .route("/ytdlp/update", post(settings::update_ytdlp))
        .route("/logs", get(logs::lines))
}

#[derive(Debug, Deserialize)]
pub struct Page {
    #[serde(default)]
    page: u32,
}

impl Page {
    /// Pages count from 1; anything lower means the first.
    const fn offset(&self) -> u32 {
        self.page.saturating_sub(1).saturating_mul(PAGE)
    }
}
