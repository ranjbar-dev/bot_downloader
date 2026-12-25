//! A stand-in for Telegram's Bot API server. It hands out updates, answers the
//! calls the bot makes, and remembers every one of them.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path as Route, State};
use axum::routing::post;
use serde_json::{Value, json};
use tokio::sync::Notify;

pub const TOKEN: &str = "123456789:AAtest-token-with-enough-characters-0";
pub const BOT: &str = "test_bot";

#[derive(Clone, Debug)]
pub struct Call {
    pub method: String,
    pub body: Value,
}

#[derive(Default)]
struct Inner {
    calls: Vec<Call>,
    updates: VecDeque<Value>,
    next_update: i64,
    next_message: i64,
    /// Text of every message by (chat, message), to notice pointless edits.
    texts: HashMap<(i64, i64), String>,
    /// Status in the gate channel by user.
    members: HashMap<i64, String>,
    /// Errors to answer with instead, by method.
    failures: HashMap<String, VecDeque<Value>>,
    /// How long uploads take.
    upload_time: Duration,
}

#[derive(Clone, Default)]
pub struct Telegram {
    inner: Arc<Mutex<Inner>>,
    changed: Arc<Notify>,
}

impl Telegram {
    /// Starts the server on a free port (or a given one) and returns its address.
    pub async fn start(port: u16) -> (Self, String) {
        let telegram = Self::default();
        let app = axum::Router::new()
            .route("/{bot}/{method}", post(answer))
            .route("/_push", post(control_push))
            .route("/_fail", post(control_fail))
            .route("/_members", post(control_member))
            .route("/_calls", axum::routing::get(control_calls))
            .with_state(telegram.clone());
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (telegram, address)
    }

    /// Queues an update; it gets its id here.
    pub fn push(&self, mut update: Value) {
        let mut inner = self.inner.lock().unwrap();
        inner.next_update += 1;
        update["update_id"] = (700 + inner.next_update).into();
        inner.updates.push_back(update);
        drop(inner);
        self.changed.notify_waiters();
    }

    pub fn says(&self, user: i64, message_id: i64, text: &str) {
        self.push(json!({"message": {
            "message_id": message_id, "date": 1, "text": text, "chat": {"id": user, "type": "private"},
            "from": {"id": user, "is_bot": false, "first_name": "Sara", "last_name": "Test", "username": format!("user{user}")},
        }}));
    }

    pub fn presses(&self, user: i64, data: &str) {
        self.push(json!({"callback_query": {
            "id": format!("cb-{user}-{data}"), "data": data, "from": {"id": user, "is_bot": false, "first_name": "Sara"},
        }}));
    }

    pub fn member_changes(&self, channel: i64, user: i64, status: &str, date: i64) {
        self.push(json!({"chat_member": {
            "chat": {"id": channel, "type": "channel"}, "date": date, "from": {"id": user, "first_name": "Sara"},
            "new_chat_member": {"status": status, "user": {"id": user, "first_name": "Sara"}},
        }}));
    }

    pub fn set_member(&self, user: i64, status: &str) {
        self.inner.lock().unwrap().members.insert(user, status.to_owned());
    }

    /// The next call of `method` gets this error.
    pub fn fail_next(&self, method: &str, code: i64, description: &str, retry_after: Option<u64>) {
        let mut error = json!({"ok": false, "error_code": code, "description": description});
        if let Some(seconds) = retry_after {
            error["parameters"] = json!({"retry_after": seconds});
        }
        self.inner.lock().unwrap().failures.entry(method.to_owned()).or_default().push_back(error);
    }

    pub fn set_upload_time(&self, time: Duration) {
        self.inner.lock().unwrap().upload_time = time;
    }

    pub fn calls(&self, method: &str) -> Vec<Value> {
        self.inner
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|call| call.method == method)
            .map(|call| call.body.clone())
            .collect()
    }

    /// Texts of all messages sent to a chat, in order.
    pub fn messages(&self, chat: i64) -> Vec<String> {
        self.calls("sendMessage")
            .into_iter()
            .filter(|body| body["chat_id"] == chat)
            .map(|body| body["text"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    /// Waits until a call of `method` satisfies `check`.
    pub async fn wait_for(&self, method: &str, check: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..400 {
            if let Some(found) = self.calls(method).into_iter().find(|body| check(body)) {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let calls = self.inner.lock().unwrap().calls.clone();
        let list: Vec<_> = calls
            .iter()
            .filter(|call| call.method != "getUpdates")
            .map(|call| format!("{} {}", call.method, call.body))
            .collect();
        panic!("no matching {method} call; there were:\n{}", list.join("\n"));
    }

    pub async fn wait_for_text(&self, chat: i64, text: &str) {
        self.wait_for("sendMessage", |body| {
            body["chat_id"] == chat && body["text"].as_str().is_some_and(|sent| sent.contains(text))
        })
        .await;
    }
}

async fn control_push(State(telegram): State<Telegram>, Json(update): Json<Value>) -> &'static str {
    telegram.push(update);
    "ok\n"
}

async fn control_fail(State(telegram): State<Telegram>, Json(body): Json<Value>) -> &'static str {
    telegram.fail_next(
        body["method"].as_str().unwrap_or_default(),
        body["code"].as_i64().unwrap_or(400),
        body["description"].as_str().unwrap_or("Bad Request"),
        body["retry_after"].as_u64(),
    );
    "ok\n"
}

async fn control_member(State(telegram): State<Telegram>, Json(body): Json<Value>) -> &'static str {
    telegram.set_member(body["user"].as_i64().unwrap_or(0), body["status"].as_str().unwrap_or("member"));
    "ok\n"
}

async fn control_calls(State(telegram): State<Telegram>) -> Json<Value> {
    let calls = telegram.inner.lock().unwrap().calls.clone();
    Json(calls.into_iter().map(|call| json!({"method": call.method, "body": call.body})).collect())
}

fn refused(code: i64, description: &str) -> Json<Value> {
    Json(json!({"ok": false, "error_code": code, "description": description}))
}

async fn answer(
    State(telegram): State<Telegram>,
    Route((bot, method)): Route<(String, String)>,
    body: axum::body::Bytes,
) -> Json<Value> {
    if bot != format!("bot{TOKEN}") {
        return refused(401, "Unauthorized");
    }
    let body: Value = serde_json::from_slice(&body).expect("the bot sends JSON to a local server");
    {
        let mut inner = telegram.inner.lock().unwrap();
        inner.calls.push(Call { method: method.clone(), body: body.clone() });
        if let Some(error) = inner.failures.get_mut(&method).and_then(VecDeque::pop_front) {
            return Json(error);
        }
    }
    let result = match method.as_str() {
        "getMe" => json!({"id": 123_456_789, "is_bot": true, "first_name": "Test", "username": BOT}),
        "getUpdates" => telegram.updates(&body).await,
        "deleteWebhook" | "deleteMessage" | "answerCallbackQuery" => json!(true),
        "getChatMember" => {
            let user = body["user_id"].as_i64().unwrap();
            let status = telegram.inner.lock().unwrap().members.get(&user).cloned().unwrap_or_else(|| "left".into());
            json!({"status": status, "user": {"id": user, "first_name": "Sara"}})
        }
        "editMessageText" => {
            let key = (body["chat_id"].as_i64().unwrap(), body["message_id"].as_i64().unwrap());
            let text = body["text"].as_str().unwrap().to_owned();
            let mut inner = telegram.inner.lock().unwrap();
            if inner.texts.insert(key, text.clone()) == Some(text) {
                return refused(
                    400,
                    "Bad Request: message is not modified: specified new message content and reply markup are exactly the same as a current content and reply markup of the message",
                );
            }
            json!(true)
        }
        _ => {
            if let Err(problem) = check_files(&body) {
                return refused(400, &problem);
            }
            if method != "sendMessage" {
                let time = telegram.inner.lock().unwrap().upload_time;
                tokio::time::sleep(time).await;
            }
            let mut inner = telegram.inner.lock().unwrap();
            inner.next_message += 1;
            let id = 5000 + inner.next_message;
            let chat = body["chat_id"].as_i64().unwrap_or(0);
            inner.texts.insert((chat, id), body["text"].as_str().unwrap_or_default().to_owned());
            let message = json!({"message_id": id, "date": 1, "chat": {"id": chat, "type": "private"}});
            if method == "sendMediaGroup" { json!([message]) } else { message }
        }
    };
    Json(json!({"ok": true, "result": result}))
}

impl Telegram {
    async fn updates(&self, body: &Value) -> Value {
        let offset = body["offset"].as_i64().unwrap_or(0);
        for round in 0..2 {
            let changed = self.changed.notified();
            {
                let mut inner = self.inner.lock().unwrap();
                inner.updates.retain(|update| update["update_id"].as_i64().unwrap() >= offset);
                if !inner.updates.is_empty() || round == 1 {
                    return inner.updates.iter().cloned().collect();
                }
            }
            let _ = tokio::time::timeout(Duration::from_millis(500), changed).await;
        }
        json!([])
    }
}

/// The real server reads the files itself, so they must exist and be readable.
fn check_files(body: &Value) -> Result<(), String> {
    let mut paths = Vec::new();
    collect_files(body, &mut paths);
    for path in paths {
        let size = std::fs::metadata(&path).map_err(|error| format!("Bad Request: {}: {error}", path.display()))?.len();
        if size == 0 {
            return Err("Bad Request: file must be non-empty".into());
        }
    }
    Ok(())
}

fn collect_files(value: &Value, paths: &mut Vec<PathBuf>) {
    match value {
        Value::String(text) => paths.extend(local_path(text)),
        Value::Array(list) => list.iter().for_each(|value| collect_files(value, paths)),
        Value::Object(fields) => fields.values().for_each(|value| collect_files(value, paths)),
        _ => {}
    }
}

/// "file:///a%20b" to "/a b", like the real server does it.
pub fn local_path(uri: &str) -> Option<PathBuf> {
    let path = uri.strip_prefix("file://")?;
    let path = percent_encoding::percent_decode_str(path).decode_utf8().ok()?;
    Some(Path::new(path.as_ref()).to_owned())
}
