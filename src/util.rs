//! Small helpers that don't belong to any one part of the program.

use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use regex::Regex;
use sha2::{Digest, Sha256};

/// Seconds since the unix epoch. Every timestamp in the database uses this.
pub fn now() -> i64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
}

/// Random, URL-safe text carrying `bytes` bytes of entropy.
pub fn random_token(bytes: usize) -> anyhow::Result<String> {
    let mut buffer = vec![0_u8; bytes];
    getrandom::fill(&mut buffer).map_err(|error| anyhow::anyhow!("no random numbers: {error}"))?;
    Ok(URL_SAFE_NO_PAD.encode(buffer))
}

/// Random number below `limit`, for jitter and other harmless uses.
pub fn random_below(limit: u32) -> u32 {
    let mut buffer = [0_u8; 4];
    if limit == 0 || getrandom::fill(&mut buffer).is_err() {
        return 0;
    }
    u32::from_le_bytes(buffer) % limit
}

/// Bytes as lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// SHA-256 as lowercase hex.
pub fn sha256_hex(data: impl AsRef<[u8]>) -> String {
    hex(&Sha256::digest(data.as_ref()))
}

/// Cuts text to at most `limit` characters, marking the cut with an ellipsis.
pub fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(limit.saturating_sub(1)).collect();
    short.truncate(short.trim_end().len());
    short.push('…');
    short
}

/// The last `limit` characters, where command output usually says what went wrong.
pub fn tail(text: &str, limit: usize) -> &str {
    let count = text.chars().count();
    if count <= limit {
        return text;
    }
    text.char_indices().nth(count - limit).map_or(text, |(start, _)| &text[start..])
}

/// "734 MB", "3.1 GB". Uses 1024-based units, like the limits in the settings.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    #[expect(clippy::cast_precision_loss, reason = "only for display")]
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    let digits = usize::from(unit > 0 && size < 10.0);
    let text = format!("{size:.digits$}");
    let text = text.strip_suffix(".0").unwrap_or(&text);
    format!("{text} {}", UNITS[unit])
}

/// "940", "12.3K", "146K", "1.2M", the way social networks write counts.
pub fn human_count(count: u64) -> String {
    let (unit, suffix) = match count {
        0..10_000 => return count.to_string(),
        10_000..1_000_000 => (1_000, "K"),
        1_000_000..1_000_000_000 => (1_000_000, "M"),
        _ => (1_000_000_000, "B"),
    };
    let tenths = count / (unit / 10);
    if tenths >= 1000 || tenths % 10 == 0 {
        format!("{}{suffix}", tenths / 10)
    } else {
        format!("{}.{}{suffix}", tenths / 10, tenths % 10)
    }
}

/// "2 hours", "90 minutes", "1 day".
pub fn human_minutes(minutes: u32) -> String {
    let (count, unit) = match minutes {
        m if m >= 1440 && m % 1440 == 0 => (m / 1440, "day"),
        m if m >= 60 && m % 60 == 0 => (m / 60, "hour"),
        m => (m, "minute"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// Length the way Telegram counts it, in UTF-16 code units.
pub fn telegram_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// A regular expression that is part of the program. Each one is used by a
/// test, so a mistake in it can't go unnoticed.
#[expect(clippy::expect_used, reason = "the patterns are constants")]
pub fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("a valid pattern")
}

/// Matches `text` against a pattern in which `*` stands for any characters.
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(first) = parts.next() else {
        return text.is_empty();
    };
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts = parts.peekable();
    if parts.peek().is_none() {
        return rest.is_empty();
    }
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(part);
        }
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_long_and_different() {
        let first = random_token(18).unwrap();
        let second = random_token(18).unwrap();
        assert_eq!(first.len(), 24);
        assert_ne!(first, second);
        assert!(first.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte)));
    }

    #[test]
    fn hashes_like_sha256sum() {
        assert_eq!(sha256_hex("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn sizes_and_durations_read_naturally() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1536), "1.5 KB");
        assert_eq!(human_bytes(2000 << 20), "2 GB");
        assert_eq!(human_bytes(734 << 20), "734 MB");
        assert_eq!(human_minutes(120), "2 hours");
        assert_eq!(human_minutes(60), "1 hour");
        assert_eq!(human_minutes(90), "90 minutes");
        assert_eq!(human_minutes(1440), "1 day");
    }

    #[test]
    fn counts_read_like_on_social_networks() {
        for (count, text) in [(940, "940"), (9999, "9999"), (12_340, "12.3K"), (146_400, "146K"), (10_000, "10K")] {
            assert_eq!(human_count(count), text);
        }
        assert_eq!(human_count(1_250_000), "1.2M");
        assert_eq!(human_count(3_000_000_000), "3B");
    }

    #[test]
    fn cuts_text_on_character_borders() {
        assert_eq!(shorten("سلام دنیا", 5), "سلام…");
        assert_eq!(shorten("short", 10), "short");
        assert_eq!(tail("سلام دنیا", 4), "دنیا");
        assert_eq!(tail("abc", 10), "abc");
    }

    #[test]
    fn wildcards() {
        assert!(wildcard_match("*xhamster*", "ge.xhamster46.desi"));
        assert!(wildcard_match("*xhvid.*", "xhvid.com"));
        assert!(wildcard_match("example.com", "example.com"));
        assert!(!wildcard_match("example.com", "example.com.evil"));
        assert!(!wildcard_match("*xhvid.*", "youtube.com"));
        assert!(wildcard_match("*", ""));
        assert!(!wildcard_match("a*b", "a"));
        assert!(wildcard_match("a*b*c", "a-b-b-c"));
    }

    #[test]
    fn counts_utf16_units() {
        assert_eq!(telegram_len("a😀"), 3);
    }
}
