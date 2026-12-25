//! Telegram's flood control: when it says "too many requests", messages that
//! matter wait and try again, and cosmetic progress updates pause.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

use super::ApiError;

const RETRIES: usize = 5;

/// One pause for the whole bot. A flood in one chat also pauses the progress
/// display in others; that's cosmetic and keeps this simple.
#[derive(Default)]
pub struct Flood {
    until: Mutex<Option<Instant>>,
}

impl Flood {
    /// Remembers how long Telegram asked us to wait, if it did.
    pub fn note(&self, error: &ApiError) -> Option<Duration> {
        let wait = Duration::from_secs(error.retry_after()? + 1);
        *self.until.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now() + wait);
        Some(wait)
    }

    pub fn active(&self) -> bool {
        self.until.lock().unwrap_or_else(PoisonError::into_inner).is_some_and(|until| Instant::now() < until)
    }

    /// Runs `send`, waiting out flood control instead of losing the message.
    pub async fn patiently<T, F>(&self, mut send: impl FnMut() -> F) -> Result<T, ApiError>
    where
        F: Future<Output = Result<T, ApiError>>,
    {
        let mut attempt = 0;
        loop {
            let error = match send().await {
                Ok(value) => return Ok(value),
                Err(error) => error,
            };
            match self.note(&error) {
                Some(wait) if attempt < RETRIES => tokio::time::sleep(wait).await,
                _ => return Err(error),
            }
            attempt += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flood_error() -> ApiError {
        ApiError::Refused {
            method: "sendMessage",
            code: 429,
            description: "Too Many Requests".into(),
            retry_after: Some(3),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn waits_as_long_as_telegram_asks() {
        let flood = Flood::default();
        let started = Instant::now();
        let mut calls = 0;
        let result = flood
            .patiently(|| {
                calls += 1;
                std::future::ready(if calls < 3 { Err(flood_error()) } else { Ok(calls) })
            })
            .await;
        assert_eq!(result.unwrap(), 3);
        assert_eq!(started.elapsed().as_secs(), 8);
    }

    #[tokio::test(start_paused = true)]
    async fn pauses_and_gives_up_eventually() {
        let flood = Flood::default();
        assert!(!flood.active());
        let mut calls = 0;
        let result: Result<(), _> = flood
            .patiently(|| {
                calls += 1;
                std::future::ready(Err(flood_error()))
            })
            .await;
        assert!(result.is_err());
        assert_eq!(calls, 6);
        assert!(flood.active());
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(!flood.active());
    }

    #[tokio::test]
    async fn other_errors_are_returned_at_once() {
        let flood = Flood::default();
        let mut calls = 0;
        let result: Result<(), _> = flood
            .patiently(|| {
                calls += 1;
                std::future::ready(Err(ApiError::Unreachable { method: "x", reason: "boom".into(), timeout: false }))
            })
            .await;
        assert!(result.is_err());
        assert_eq!(calls, 1);
        assert!(!flood.active());
    }
}
