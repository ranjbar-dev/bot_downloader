use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, header};
use axum::response::IntoResponse;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Answer;
use crate::app::App;
use crate::web::auth::{self, Admin, ClientIp};
use crate::web::{Failure, Input};

#[derive(Deserialize)]
pub struct Login {
    username: String,
    password: String,
}

pub async fn sign_in(
    State(app): State<Arc<App>>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Input(login): Input<Login>,
) -> Result<impl IntoResponse, Failure> {
    auth::check_own_page(&headers)?;
    let agent = headers.get(header::USER_AGENT).and_then(|value| value.to_str().ok()).unwrap_or_default();
    let cookie = auth::sign_in(&app, ip, agent, login.username, login.password).await?;
    Ok(([(header::SET_COOKIE, cookie)], Json(json!({}))))
}

#[derive(Deserialize)]
pub struct Logout {
    #[serde(default)]
    everywhere: bool,
}

pub async fn sign_out(
    State(app): State<Arc<App>>,
    admin: Admin,
    Input(logout): Input<Logout>,
) -> Result<impl IntoResponse, Failure> {
    let cookie = auth::sign_out(&app, admin, logout.everywhere).await?;
    Ok(([(header::SET_COOKIE, cookie)], Json(json!({}))))
}

pub async fn me(admin: Admin) -> Answer<Value> {
    Ok(Json(json!({"username": admin.username})))
}

#[derive(Deserialize)]
pub struct PasswordChange {
    current: String,
    password: String,
}

pub async fn change_password(
    State(app): State<Arc<App>>,
    admin: Admin,
    Input(change): Input<PasswordChange>,
) -> Answer<Value> {
    auth::change_password(&app, &admin, change.current, change.password).await?;
    Ok(Json(json!({})))
}
