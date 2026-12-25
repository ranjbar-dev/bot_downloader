//! Users and messages to them.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use serde_json::{Value, json};
use tracing::info;

use super::{Answer, PAGE, Page};
use crate::app::App;
use crate::bot::Session;
use crate::broadcast::Broadcaster;
use crate::store::{BroadcastRow, BroadcastState, UserFilter, UserRow};
use crate::telegram::SendOptions;
use crate::util::{now, telegram_len};
use crate::web::auth::Admin;
use crate::web::{Failure, Input};

#[derive(Deserialize)]
pub struct Search {
    #[serde(default)]
    search: String,
    #[serde(default)]
    filter: UserFilter,
}

pub async fn list(
    State(app): State<Arc<App>>,
    _: Admin,
    Query(search): Query<Search>,
    Query(page): Query<Page>,
) -> Answer<Value> {
    let (rows, total) = app.db.users(search.search, search.filter, PAGE, page.offset()).await?;
    Ok(Json(json!({"rows": rows, "total": total, "size": PAGE})))
}

async fn user_or_missing(app: &App, id: i64) -> Result<UserRow, Failure> {
    app.db.user(id).await?.ok_or_else(|| Failure::missing("There is no such user."))
}

fn connected(app: &App) -> Result<Arc<Session>, Failure> {
    app.telegram.session().ok_or_else(|| Failure::conflict("The bot isn't connected to Telegram right now."))
}

pub async fn detail(State(app): State<Arc<App>>, _: Admin, Path(id): Path<i64>) -> Answer<UserRow> {
    Ok(Json(user_or_missing(&app, id).await?))
}

#[derive(Deserialize)]
pub struct Ban {
    #[serde(default)]
    reason: String,
}

pub async fn ban(
    State(app): State<Arc<App>>,
    _: Admin,
    Path(id): Path<i64>,
    Input(ban): Input<Ban>,
) -> Answer<UserRow> {
    app.db.set_ban(id, Some((now(), ban.reason.trim().to_owned()))).await?;
    info!(user = id, "banned");
    Ok(Json(user_or_missing(&app, id).await?))
}

pub async fn unban(State(app): State<Arc<App>>, _: Admin, Path(id): Path<i64>) -> Answer<UserRow> {
    app.db.set_ban(id, None).await?;
    info!(user = id, "ban lifted");
    Ok(Json(user_or_missing(&app, id).await?))
}

/// Asks Telegram anew instead of relying on what was reported last.
pub async fn check_membership(State(app): State<Arc<App>>, _: Admin, Path(id): Path<i64>) -> Answer<UserRow> {
    let channel = app.settings.get().gate_channel.ok_or_else(|| Failure::conflict("No channel is set."))?;
    let status = connected(&app)?
        .api
        .member_status(channel, id)
        .await
        .map_err(|error| Failure::conflict(format!("Telegram says: {error}")))?;
    app.db.record_member(id, status, now()).await?;
    Ok(Json(user_or_missing(&app, id).await?))
}

#[derive(Deserialize)]
pub struct Text {
    text: String,
    #[serde(default)]
    html: bool,
}

impl Text {
    fn checked(self) -> Result<Self, Failure> {
        let text = self.text.trim().to_owned();
        match telegram_len(&text) {
            0 => Err(Failure::on_field("text", "Write a message first.")),
            1..=4096 => Ok(Self { text, ..self }),
            _ => Err(Failure::on_field("text", "Telegram messages can have at most 4096 characters.")),
        }
    }
}

pub async fn message(
    State(app): State<Arc<App>>,
    _: Admin,
    Path(id): Path<i64>,
    Input(text): Input<Text>,
) -> Answer<Value> {
    let text = text.checked()?;
    user_or_missing(&app, id).await?;
    let options = SendOptions { html: text.html, ..SendOptions::default() };
    match connected(&app)?.api.send_message(id, &text.text, &options).await {
        Ok(_) => Ok(Json(json!({}))),
        Err(error) if error.is_unreachable_person() => {
            app.db.set_unreachable(id).await?;
            Err(Failure::conflict("This person has blocked the bot or closed their account."))
        }
        Err(error) => Err(Failure::conflict(format!("Telegram says: {error}"))),
    }
}

pub async fn broadcasts(State(app): State<Arc<App>>, _: Admin) -> Answer<Value> {
    let rows: Vec<BroadcastRow> = app.db.broadcasts(20).await?;
    Ok(Json(json!({"rows": rows, "audience": app.db.broadcast_audience().await?})))
}

pub async fn start_broadcast(State(app): State<Arc<App>>, _: Admin, Input(text): Input<Text>) -> Answer<Value> {
    let text = text.checked()?;
    if app.db.active_broadcast().await?.is_some() {
        return Err(Failure::conflict("Another broadcast is still running."));
    }
    if app.db.broadcast_audience().await? == 0 {
        return Err(Failure::conflict("Nobody has used the bot yet."));
    }
    let id = Broadcaster::start(&app, text.text, text.html).await?;
    info!(id, "broadcast started");
    Ok(Json(json!({"id": id})))
}

pub async fn stop_broadcast(State(app): State<Arc<App>>, _: Admin, Path(id): Path<i64>) -> Answer<Value> {
    app.db.finish_broadcast(id, BroadcastState::Stopped, now()).await?;
    Ok(Json(json!({})))
}
