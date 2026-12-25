//! Log output, and a copy of the latest lines for the dashboard.
//!
//! Secrets never get into either: bot tokens and passwords in addresses are
//! replaced before a line is written anywhere.

use std::collections::VecDeque;
use std::fmt::{self, Write as _};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use regex::Regex;
use serde::Serialize;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

use crate::util::now;

const KEEP: usize = 2000;

#[derive(Clone, Debug, Serialize)]
pub struct LogLine {
    /// Counts up, so a reader can ask for everything after the last line it has.
    pub id: u64,
    pub time: i64,
    pub level: &'static str,
    pub text: String,
}

#[derive(Default)]
struct Lines {
    next: u64,
    list: VecDeque<LogLine>,
}

#[derive(Clone, Default)]
pub struct LogBuffer {
    lines: Arc<Mutex<Lines>>,
}

impl LogBuffer {
    /// Starts logging for the whole program.
    pub fn install() -> Self {
        let buffer = Self::default();
        let filter = EnvFilter::try_from_env("LOG").unwrap_or_else(|_| EnvFilter::new("info"));
        tracing_subscriber::registry().with(filter).with(buffer.clone()).init();
        buffer
    }

    fn push(&self, level: Level, text: String) {
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.next += 1;
        let line = LogLine { id: lines.next, time: now(), level: level.as_str(), text };
        if lines.list.len() == KEEP {
            lines.list.pop_front();
        }
        lines.list.push_back(line);
    }

    /// Lines newer than `after`, oldest first.
    pub fn after(&self, after: u64) -> Vec<LogLine> {
        let lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.list.iter().filter(|line| line.id > after).cloned().collect()
    }
}

impl<S: Subscriber> Layer<S> for LogBuffer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut text = Text::default();
        event.record(&mut text);
        let text = without_secrets(&text.finish());
        let level = *event.metadata().level();
        // The journal adds time and program name by itself.
        println!("{level:>5} {text}");
        self.push(level, text);
    }
}

/// Puts an event into one line: the message, then "name=value" pairs.
#[derive(Default)]
struct Text {
    message: String,
    fields: String,
}

impl Text {
    fn finish(self) -> String {
        format!("{}{}", self.message, self.fields)
    }
}

impl Visit for Text {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.record_debug(field, &format_args!("{value}"));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let _ = if field.name() == "message" {
            write!(self.message, "{value:?}")
        } else {
            write!(self.fields, " {}={value:?}", field.name())
        };
    }
}

fn without_secrets(text: &str) -> String {
    static SECRETS: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        [
            // Bot tokens, also right after "/bot" in an address.
            (r"\d{6,}:[A-Za-z0-9_-]{30,}", "[bot token]"),
            // https://user:password@host
            (r"://[^/\s:@]+:[^/\s@]+@", "://[login]@"),
        ]
        .into_iter()
        .filter_map(|(pattern, replacement)| Some((Regex::new(pattern).ok()?, replacement)))
        .collect()
    });
    let mut text = text.to_owned();
    for (pattern, replacement) in SECRETS.iter() {
        if pattern.is_match(&text) {
            text = pattern.replace_all(&text, *replacement).into_owned();
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_replaced() {
        let line =
            "http://127.0.0.1:8081/bot1234567890:AAbbCCddEEffGGhhIIjjKKllMMnnOOpp_-1/getMe via socks5h://me:pw@host:1";
        assert_eq!(without_secrets(line), "http://127.0.0.1:8081/bot[bot token]/getMe via socks5h://[login]@host:1");
        assert_eq!(without_secrets("https://x.com/a at 12:30"), "https://x.com/a at 12:30");
    }

    #[test]
    fn keeps_the_latest_lines() {
        let buffer = LogBuffer::default();
        tracing::subscriber::with_default(tracing_subscriber::registry().with(buffer.clone()), || {
            tracing::warn!(job = 3, reason = "too big", "download failed");
        });
        for number in 0..KEEP {
            buffer.push(Level::INFO, number.to_string());
        }
        let lines = buffer.after(0);
        assert_eq!(lines.len(), KEEP);
        assert_eq!(buffer.after(lines[KEEP - 1].id).len(), 0);
        assert_eq!(buffer.after(lines[KEEP - 3].id).len(), 2);
    }

    #[test]
    fn formats_events_as_one_line() {
        let buffer = LogBuffer::default();
        tracing::subscriber::with_default(tracing_subscriber::registry().with(buffer.clone()), || {
            tracing::warn!(job = 3, reason = "too big", "download failed");
        });
        let line = &buffer.after(0)[0];
        assert_eq!((line.level, line.text.as_str()), ("WARN", "download failed job=3 reason=too big"));
    }
}
