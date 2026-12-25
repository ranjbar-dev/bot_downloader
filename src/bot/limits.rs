//! Per-person limits: how often someone may ask, and how often the bot repeats
//! itself.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

/// Counts requests per person over a sliding window.
#[derive(Default)]
pub struct RateLimiter {
    requests: Mutex<HashMap<i64, VecDeque<Instant>>>,
}

impl RateLimiter {
    pub fn allow(&self, user_id: i64, most: u32, window: Duration) -> bool {
        let now = Instant::now();
        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        let times = requests.entry(user_id).or_default();
        while times.front().is_some_and(|time| now.duration_since(*time) >= window) {
            times.pop_front();
        }
        if times.len() >= most as usize {
            return false;
        }
        times.push_back(now);
        true
    }

    /// Forgets people who haven't asked for anything within the window.
    pub fn tidy(&self, window: Duration) {
        let now = Instant::now();
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, times| times.back().is_some_and(|time| now.duration_since(*time) < window));
    }
}

/// Lets a message through once per person and minute.
#[derive(Default)]
pub struct Reminder {
    last: Mutex<HashMap<i64, Instant>>,
}

const REMIND_EVERY: Duration = Duration::from_secs(60);

impl Reminder {
    pub fn due(&self, user_id: i64) -> bool {
        let now = Instant::now();
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if last.get(&user_id).is_some_and(|time| now.duration_since(*time) < REMIND_EVERY) {
            return false;
        }
        last.retain(|_, time| now.duration_since(*time) < REMIND_EVERY);
        last.insert(user_id, now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[tokio::test(start_paused = true)]
    async fn limits_each_person_separately() {
        let limiter = RateLimiter::default();
        assert!(limiter.allow(1, 2, MINUTE));
        tokio::time::advance(MINUTE / 2).await;
        assert!(limiter.allow(1, 2, MINUTE));
        assert!(!limiter.allow(1, 2, MINUTE));
        assert!(limiter.allow(2, 2, MINUTE));
        tokio::time::advance(MINUTE / 2).await;
        assert!(limiter.allow(1, 2, MINUTE), "the first request has left the window");
        assert!(!limiter.allow(1, 2, MINUTE));
        tokio::time::advance(MINUTE).await;
        limiter.tidy(MINUTE);
        assert!(limiter.requests.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn reminds_once_a_minute() {
        let reminder = Reminder::default();
        assert!(reminder.due(1));
        assert!(!reminder.due(1));
        assert!(reminder.due(2));
        tokio::time::advance(MINUTE).await;
        assert!(reminder.due(1));
    }
}
