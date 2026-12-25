//! Some proxies can leave through different addresses, like the WARP proxy next
//! to this bot. Sites like YouTube refuse many of those: some at once, some only
//! when it comes to the file itself. The proxy can't notice the second kind, so
//! the bot tells it which address didn't work and gets another one.
//!
//! Its address for that is `PROXY_RENEW_URL`: GET names the current exit, POST
//! with an exit that didn't work answers as soon as there is a better one.

use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use tracing::{info, warn};

/// Finding an address that the site accepts takes the proxy a while.
const PATIENCE: Duration = Duration::from_secs(70);

#[derive(Debug, Deserialize)]
struct Answer {
    accepted: bool,
    address: Option<String>,
}

/// The address the proxy leaves through right now, if it says.
pub async fn current(proxy: &str) -> Option<String> {
    ask(client()?.get(proxy)).await.ok()?.address
}

/// Reports `used` as refused and waits for another address. Returns false if
/// there is none; trying again makes little sense then.
pub async fn replace(proxy: &str, used: Option<&str>) -> bool {
    let Some(client) = client() else { return false };
    let mut request = client.post(proxy);
    if let Some(used) = used {
        request = request.json(&json!({"address": used}));
    }
    match ask(request).await {
        Ok(Answer { accepted: true, address }) => {
            info!(refused = used, now = address, "the proxy changed its address");
            true
        }
        Ok(_) => {
            warn!("the proxy found no address that the site accepts");
            false
        }
        Err(error) => {
            warn!(%error, "can't ask the proxy for another address");
            false
        }
    }
}

fn client() -> Option<reqwest::Client> {
    reqwest::Client::builder().timeout(PATIENCE).no_proxy().build().ok()
}

async fn ask(request: reqwest::RequestBuilder) -> reqwest::Result<Answer> {
    request.send().await?.error_for_status()?.json().await
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::routing::get;

    use super::*;

    /// A proxy that accepts everything except being told nothing.
    async fn proxy(answer: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new().route(
            "/",
            get(|| async { r#"{"accepted": true, "address": "::1"}"# }).post(move |body: String| async move {
                if body.is_empty() || body == r#"{"address":"::1"}"# { answer } else { "what?" }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await });
        format!("http://{address}/")
    }

    #[tokio::test]
    async fn names_the_refused_address() {
        let good = proxy(r#"{"accepted": true, "address": "::2"}"#).await;
        assert_eq!(current(&good).await.as_deref(), Some("::1"));
        assert!(replace(&good, Some("::1")).await);
        assert!(replace(&good, None).await);
        assert!(!replace(&good, Some("other")).await);
    }

    #[tokio::test]
    async fn believes_only_a_clear_yes() {
        assert!(!replace(&proxy(r#"{"accepted": false, "address": null}"#).await, None).await);
        assert!(!replace("http://127.0.0.1:1/", None).await);
        assert_eq!(current("http://127.0.0.1:1/").await, None);
    }
}
