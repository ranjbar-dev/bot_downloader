//! A thin client for Telegram's Bot API.
//!
//! With our own Bot API server (`local`), media is handed over as a file path:
//! nothing is copied and files may be up to 2000 MB. The public server gets a
//! normal upload instead. Mixing the two up would fail in confusing ways, so
//! only this module knows the difference.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tokio_util::io::ReaderStream;

use super::types::{ChatMember, Me, Update};

const QUICK: Duration = Duration::from_secs(30);
/// How long Telegram may keep an update request open while nothing happens.
const POLL_SECONDS: u64 = 50;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("{method}: {description}")]
    Refused {
        method: &'static str,
        code: i64,
        description: String,
        /// Seconds to wait before trying again.
        retry_after: Option<u64>,
    },
    #[error("{method}: {reason}")]
    Unreachable { method: &'static str, reason: String, timeout: bool },
}

impl ApiError {
    pub const fn code(&self) -> Option<i64> {
        match self {
            Self::Refused { code, .. } => Some(*code),
            Self::Unreachable { .. } => None,
        }
    }

    pub const fn retry_after(&self) -> Option<u64> {
        match self {
            Self::Refused { code: 429, retry_after, .. } => *retry_after,
            _ => None,
        }
    }

    fn says(&self, words: &str) -> bool {
        matches!(self, Self::Refused { description, .. } if description.to_ascii_lowercase().contains(words))
    }

    /// The server was away for a moment, e.g. because it restarted. A request
    /// that ran out of time isn't repeated: it may have gone through.
    pub const fn is_temporary(&self) -> bool {
        match self {
            Self::Unreachable { timeout, .. } => !*timeout,
            Self::Refused { code, .. } => *code >= 500,
        }
    }

    /// The new text equals the old one, so there was nothing to do.
    pub fn is_not_modified(&self) -> bool {
        self.says("message is not modified")
    }

    /// The user deleted the message.
    pub fn is_message_gone(&self) -> bool {
        self.says("message to edit not found")
            || self.says("message can't be edited")
            || self.says("message to delete not found")
    }

    /// The person blocked the bot, never started it, or no longer exists.
    pub fn is_unreachable_person(&self) -> bool {
        self.code() == Some(403) || self.says("chat not found") || self.says("user is deactivated")
    }

    /// Telegram can't show this picture as a photo; as a file it works.
    pub fn is_bad_photo(&self) -> bool {
        self.says("photo_invalid_dimensions")
            || self.says("image_process_failed")
            || self.says("photo_ext_invalid")
            || self.says("too big for a photo")
    }
}

#[derive(Clone)]
pub struct BotApi {
    http: reqwest::Client,
    /// ".../bot<token>/"; never print this.
    base: Arc<str>,
    local: bool,
}

/// Optional parts of a text message.
#[derive(Clone, Debug, Default)]
pub struct SendOptions {
    pub reply_to: Option<i64>,
    pub buttons: Option<Value>,
    pub html: bool,
}

/// Fields of a media message. Files are added with [`MediaFields::file`].
#[derive(Clone, Debug, Default)]
pub struct MediaFields {
    fields: Map<String, Value>,
    uploads: Vec<(String, PathBuf)>,
    local: bool,
}

impl MediaFields {
    pub fn set(&mut self, name: &str, value: impl Into<Value>) -> &mut Self {
        self.fields.insert(name.to_owned(), value.into());
        self
    }

    pub fn set_some(&mut self, name: &str, value: Option<impl Into<Value>>) -> &mut Self {
        if let Some(value) = value {
            self.set(name, value);
        }
        self
    }

    /// The text that stands for a file in a field or inside a media group.
    pub fn file(&mut self, path: &Path) -> String {
        if self.local {
            return file_uri(path);
        }
        let name = format!("file{}", self.uploads.len());
        self.uploads.push((name.clone(), path.to_owned()));
        format!("attach://{name}")
    }
}

/// The server decodes percent signs, and needs the scheme: it takes a bare
/// path for a web address without a host.
pub fn file_uri(path: &Path) -> String {
    const ESCAPE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'/').remove(b'-').remove(b'_').remove(b'.').remove(b'~');
    let path = path.to_string_lossy();
    format!("file://{}", utf8_percent_encode(&path, ESCAPE))
}

#[derive(Deserialize)]
struct Answer {
    ok: bool,
    result: Option<Value>,
    error_code: Option<i64>,
    description: Option<String>,
    parameters: Option<Parameters>,
}

#[derive(Deserialize)]
struct Parameters {
    retry_after: Option<u64>,
}

impl BotApi {
    pub fn new(server: &str, token: &str, local: bool) -> reqwest::Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).no_proxy().build()?,
            base: format!("{server}/bot{token}/").into(),
            local,
        })
    }

    pub fn media(&self) -> MediaFields {
        MediaFields { local: self.local, ..MediaFields::default() }
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: &'static str,
        body: &Value,
        limit: Duration,
    ) -> Result<T, ApiError> {
        let request = self.http.post(format!("{}{method}", self.base)).json(body).timeout(limit);
        Self::finish(method, request).await
    }

    async fn finish<T: DeserializeOwned>(
        method: &'static str,
        request: reqwest::RequestBuilder,
    ) -> Result<T, ApiError> {
        let unreachable = |error: reqwest::Error| {
            // The address contains the bot token.
            let error = error.without_url();
            let mut reason = error.to_string();
            if let Some(cause) = std::error::Error::source(&error) {
                reason = format!("{reason}: {cause}");
            }
            ApiError::Unreachable { method, reason, timeout: error.is_timeout() }
        };
        let response = request.send().await.map_err(unreachable)?;
        let status = response.status();
        let body = response.bytes().await.map_err(unreachable)?;
        let answer: Answer = serde_json::from_slice(&body).map_err(|_| ApiError::Unreachable {
            method,
            reason: format!("unexpected answer (HTTP {})", status.as_u16()),
            timeout: false,
        })?;
        if !answer.ok {
            return Err(ApiError::Refused {
                method,
                code: answer.error_code.unwrap_or(0),
                description: answer.description.unwrap_or_else(|| "no reason given".to_owned()),
                retry_after: answer.parameters.and_then(|parameters| parameters.retry_after),
            });
        }
        serde_json::from_value(answer.result.unwrap_or(Value::Null)).map_err(|error| ApiError::Unreachable {
            method,
            reason: format!("unexpected answer: {error}"),
            timeout: true,
        })
    }

    pub async fn get_me(&self) -> Result<Me, ApiError> {
        self.call("getMe", &json!({}), QUICK).await
    }

    pub async fn delete_webhook(&self) -> Result<bool, ApiError> {
        self.call("deleteWebhook", &json!({}), QUICK).await
    }

    /// Waits for news. Telegram forgets everything before `offset`.
    pub async fn get_updates(&self, offset: Option<i64>) -> Result<Vec<Update>, ApiError> {
        let mut body = json!({
            "timeout": POLL_SECONDS,
            // chat_member isn't sent unless asked for; the channel gate needs it.
            "allowed_updates": ["message", "callback_query", "chat_member"],
        });
        if let Some(offset) = offset {
            body["offset"] = offset.into();
        }
        let updates: Vec<Value> = self.call("getUpdates", &body, Duration::from_secs(POLL_SECONDS + 15)).await?;
        Ok(updates
            .into_iter()
            .filter_map(|update| {
                let id = update.get("update_id").and_then(Value::as_i64)?;
                match serde_json::from_value(update) {
                    Ok(update) => Some(update),
                    Err(error) => {
                        // One odd update must not stop all the others.
                        tracing::warn!(id, %error, "skipping an update that can't be read");
                        Some(Update { update_id: id, message: None, callback_query: None, chat_member: None })
                    }
                }
            })
            .collect())
    }

    /// Returns the id of the new message.
    pub async fn send_message(&self, chat_id: i64, text: &str, options: &SendOptions) -> Result<i64, ApiError> {
        let mut body = json!({"chat_id": chat_id, "text": text});
        if let Some(message_id) = options.reply_to {
            body["reply_parameters"] = json!({"message_id": message_id, "allow_sending_without_reply": true});
        }
        if let Some(buttons) = &options.buttons {
            body["reply_markup"] = json!({"inline_keyboard": buttons});
        }
        if options.html {
            body["parse_mode"] = "HTML".into();
        }
        let message: Value = self.call("sendMessage", &body, QUICK).await?;
        Ok(message.get("message_id").and_then(Value::as_i64).unwrap_or(0))
    }

    pub async fn edit_message(&self, chat_id: i64, message_id: i64, text: &str) -> Result<(), ApiError> {
        let body = json!({"chat_id": chat_id, "message_id": message_id, "text": text});
        match self.call::<Value>("editMessageText", &body, QUICK).await {
            Err(error) if error.is_not_modified() => Ok(()),
            result => result.map(drop),
        }
    }

    pub async fn delete_message(&self, chat_id: i64, message_id: i64) -> Result<(), ApiError> {
        let body = json!({"chat_id": chat_id, "message_id": message_id});
        self.call::<Value>("deleteMessage", &body, QUICK).await.map(drop)
    }

    /// Answers a button press with a notice, or a pop-up if `alert` is set.
    pub async fn answer_callback(&self, id: &str, text: &str, alert: bool) -> Result<(), ApiError> {
        let body = json!({"callback_query_id": id, "text": text, "show_alert": alert});
        self.call::<Value>("answerCallbackQuery", &body, QUICK).await.map(drop)
    }

    /// The person's status in a channel: "member", "left" and so on.
    pub async fn member_status(&self, chat_id: i64, user_id: i64) -> Result<String, ApiError> {
        let body = json!({"chat_id": chat_id, "user_id": user_id});
        let member: ChatMember = self.call("getChatMember", &body, QUICK).await?;
        Ok(member.status)
    }

    /// Sends files. Telegram answers only after it has received them, so big
    /// files need a generous limit.
    pub async fn send_media(&self, method: &'static str, media: &MediaFields, limit: Duration) -> Result<(), ApiError> {
        if media.uploads.is_empty() {
            return self.call::<Value>(method, &Value::Object(media.fields.clone()), limit).await.map(drop);
        }
        let mut form = Form::new();
        for (name, value) in &media.fields {
            let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
            form = form.text(name.clone(), text);
        }
        for (name, path) in &media.uploads {
            let part = upload(path).await.map_err(|error| ApiError::Unreachable {
                method,
                reason: format!("can't read the file: {error}"),
                timeout: true,
            })?;
            form = form.part(name.clone(), part);
        }
        let request = self.http.post(format!("{}{method}", self.base)).multipart(form).timeout(limit);
        Self::finish::<Value>(method, request).await.map(drop)
    }
}

async fn upload(path: &Path) -> std::io::Result<Part> {
    let file = tokio::fs::File::open(path).await?;
    let length = file.metadata().await?.len();
    let name = path.file_name().map_or_else(|| "file".into(), |name| name.to_string_lossy().into_owned());
    Ok(Part::stream_with_length(reqwest::Body::wrap_stream(ReaderStream::new(file)), length).file_name(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(code: i64, description: &str) -> ApiError {
        ApiError::Refused { method: "x", code, description: description.into(), retry_after: Some(7) }
    }

    /// Getting this backwards fails silently: the public server would take the
    /// path for the id of an old file.
    #[test]
    fn local_server_gets_paths_and_public_server_gets_uploads() {
        let path = Path::new("/var/lib/igsave/cache/ab/001-a b%.mp4");
        let local = BotApi::new("http://127.0.0.1:8081", "1:a", true).unwrap();
        let mut media = local.media();
        assert_eq!(media.file(path), "file:///var/lib/igsave/cache/ab/001-a%20b%25.mp4");
        assert_eq!(media.uploads.len(), 0);

        let public = BotApi::new("https://api.telegram.org", "1:a", false).unwrap();
        let mut media = public.media();
        assert_eq!(media.file(path), "attach://file0");
        assert_eq!(media.file(path), "attach://file1");
        assert_eq!(media.uploads.len(), 2);
    }

    #[test]
    fn recognises_errors() {
        assert!(refused(400, "Bad Request: message is not modified: specified new message content").is_not_modified());
        assert!(refused(400, "Bad Request: message to edit not found").is_message_gone());
        assert!(refused(403, "Forbidden: bot was blocked by the user").is_unreachable_person());
        assert!(refused(400, "Bad Request: chat not found").is_unreachable_person());
        assert!(refused(400, "Bad Request: PHOTO_INVALID_DIMENSIONS").is_bad_photo());
        assert_eq!(refused(429, "Too Many Requests: retry after 7").retry_after(), Some(7));
        assert_eq!(refused(400, "other").retry_after(), None);
        assert_eq!(refused(400, "Bad Request: other").to_string(), "x: Bad Request: other");
    }

    #[tokio::test]
    async fn network_errors_do_not_contain_the_token() {
        let api = BotApi::new("http://127.0.0.1:1", "123456:SECRET", true).unwrap();
        let error = api.get_me().await.unwrap_err();
        assert!(!format!("{error} {error:?}").contains("SECRET"));
    }
}
