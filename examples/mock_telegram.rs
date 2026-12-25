//! The mock Telegram server of the integration tests as a program of its own,
//! for trying out the bot by hand:
//!
//!   cargo run --example mock_telegram 8099
//!   BOT_API_URL=http://127.0.0.1:8099 BOT_TOKEN=<token printed below> igsave run
//!   curl 127.0.0.1:8099/_push -d '{"message": {...}}' -H 'content-type: application/json'
//!   curl 127.0.0.1:8099/_calls

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, reason = "shared with the tests")]

#[path = "../tests/integration/telegram.rs"]
mod telegram;

#[tokio::main]
async fn main() {
    let port = std::env::args().nth(1).and_then(|port| port.parse().ok()).unwrap_or(8099);
    let (_telegram, address) = telegram::Telegram::start(port).await;
    println!("listening on {address}, bot token {}", telegram::TOKEN);
    std::future::pending::<()>().await;
}
