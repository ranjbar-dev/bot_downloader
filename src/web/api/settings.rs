use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tracing::info;

use super::Answer;
use crate::app::App;
use crate::platform::SITES;
use crate::telegram::BotApi;
use crate::web::auth::Admin;
use crate::web::{Failure, Input};

pub async fn get(State(app): State<Arc<App>>, _: Admin) -> Answer<Value> {
    Ok(Json(everything(&app).await?))
}

async fn everything(app: &App) -> Result<Value, Failure> {
    let settings = app.settings.get();
    let sites: Vec<_> = SITES
        .iter()
        .map(|site| {
            let access = site.access_name();
            json!({
                "name": site.name,
                "label": site.label,
                "enabled": settings.site_enabled(site.name),
                // Set for a site that uses the access of another one.
                "access": (access != site.name).then_some(access),
                "proxy": settings.proxy_for(access).unwrap_or_default(),
                "cookies_at": app.cookies.changed_at(access),
            })
        })
        .collect();
    let token = app.settings.bot_token(&app.config).await?;
    Ok(json!({
        "settings": *settings,
        "sites": sites,
        "bot": app.telegram.status(),
        // The part before the colon is the bot's public id.
        "bot_id": token.as_deref().and_then(|token| token.split(':').next()),
        "ytdlp": app.ytdlp.status(),
        "local_server": app.config.bot_api_is_local(),
        "public_url": app.config.public_url,
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

pub async fn change(State(app): State<Arc<App>>, _: Admin, Input(changes): Input<Map<String, Value>>) -> Answer<Value> {
    let old = app.settings.get();
    let names: Vec<_> = changes.keys().cloned().collect();
    let new = old.merged(changes)?;
    if new.gate_channel != old.gate_channel {
        // Who is in the old channel says nothing about the new one.
        app.db.forget_members().await?;
    }
    app.settings.save(new).await?;
    info!(changed = names.join(", "), "settings saved");
    Ok(Json(everything(&app).await?))
}

#[derive(Deserialize)]
pub struct Token {
    token: String,
}

/// Tries the token before it replaces the old one.
pub async fn change_token(State(app): State<Arc<App>>, _: Admin, Input(new): Input<Token>) -> Answer<Value> {
    let token = new.token.trim();
    let looks_right = token.split_once(':').is_some_and(|(id, secret)| {
        id.len() >= 6 && id.bytes().all(|byte| byte.is_ascii_digit()) && secret.len() >= 30
    }) && token.bytes().all(|byte| byte.is_ascii_alphanumeric() || b":_-".contains(&byte));
    if !looks_right {
        return Err(Failure::on_field("token", "That isn't a bot token. BotFather's tokens look like 123456789:AAE…"));
    }
    let api =
        BotApi::new(&app.config.bot_api_url, token, app.config.bot_api_is_local()).map_err(anyhow::Error::from)?;
    let me = api
        .get_me()
        .await
        .map_err(|error| Failure::on_field("token", format!("Telegram doesn't accept this token ({error}).")))?;
    app.settings.save_bot_token(token).await?;
    app.telegram.reconnect();
    info!(bot = me.username, "bot token replaced");
    Ok(Json(json!({"username": me.username})))
}

#[derive(Deserialize)]
pub struct CookieFile {
    text: String,
}

pub async fn save_cookies(
    State(app): State<Arc<App>>,
    _: Admin,
    Path(site): Path<String>,
    Input(file): Input<CookieFile>,
) -> Answer<Value> {
    app.cookies.save(&site, &file.text).await.map_err(|error| Failure::bad(error.to_string()))?;
    info!(site, "cookies saved");
    Ok(Json(everything(&app).await?))
}

pub async fn remove_cookies(State(app): State<Arc<App>>, _: Admin, Path(site): Path<String>) -> Answer<Value> {
    app.cookies.remove(&site).await?;
    info!(site, "cookies removed");
    Ok(Json(everything(&app).await?))
}

/// Starts in the background; the page follows along through the live updates.
pub async fn update_ytdlp(State(app): State<Arc<App>>, _: Admin) -> Answer<Value> {
    let nightly = app.settings.get().ytdlp_nightly;
    tokio::spawn({
        let app = app.clone();
        async move { app.ytdlp.update(nightly).await }
    });
    Ok(Json(json!({})))
}
