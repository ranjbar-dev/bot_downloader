//! Some proxies can leave through different addresses, like the WARP proxy next
//! to this bot. When a site refuses the current address, such a proxy can be
//! asked for another one. Its address for that is `PROXY_RENEW_URL`.

use std::time::Duration;

use tracing::{info, warn};

/// Finding an address that the site accepts takes the proxy a while.
const PATIENCE: Duration = Duration::from_secs(70);

/// Asks for another address and waits until it's in use. Returns false if there
/// is none; trying again makes little sense then.
pub async fn renew(address: &str) -> bool {
    match ask(address).await {
        Ok(true) => {
            info!("the proxy has a new address");
            true
        }
        Ok(false) => {
            warn!("the proxy found no address that the site accepts");
            false
        }
        Err(error) => {
            warn!(%error, "can't ask the proxy for a new address");
            false
        }
    }
}

async fn ask(address: &str) -> reqwest::Result<bool> {
    #[derive(serde::Deserialize)]
    struct Answer {
        accepted: bool,
    }
    let http = reqwest::Client::builder().timeout(PATIENCE).no_proxy().build()?;
    let answer: Answer = http.post(address).send().await?.error_for_status()?.json().await?;
    Ok(answer.accepted)
}

#[cfg(test)]
mod tests {
    use axum::routing::post;

    use super::*;

    async fn answering(text: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = axum::Router::new().route("/", post(move || async move { text }));
        tokio::spawn(async move { axum::serve(listener, app).await });
        format!("http://{address}/")
    }

    #[tokio::test]
    async fn believes_only_a_clear_yes() {
        assert!(renew(&answering(r#"{"accepted": true, "address": "1.1.1.1"}"#).await).await);
        assert!(!renew(&answering(r#"{"accepted": false}"#).await).await);
        assert!(!renew(&answering("no idea").await).await);
        assert!(!renew("http://127.0.0.1:1/").await);
    }
}
