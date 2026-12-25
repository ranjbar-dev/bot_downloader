//! Everything the bot says. Each message starts with an emoji.

use crate::util::{human_bytes, human_minutes};

pub const BUSY: &str = "🚦 Bot's busy, try again in a moment.";
pub const UNSUPPORTED: &str = "🚫 That link isn't supported.";
pub const BANNED: &str = "🚫 You can't use this bot.";
pub const GATE_PROBLEM: &str = "⚠️ Couldn't verify membership, try again shortly.";
pub const JOIN_FIRST: &str = "🔒 You need to join our channel to use this bot.";
pub const SLOW_DOWN: &str = "⏳ Too many requests, slow down.";

pub const JOIN_BUTTON: &str = "📢 Join Channel";
pub const JOINED_BUTTON: &str = "✅ I joined the channel";
pub const NOT_JOINED: &str = "❌ You haven't joined the channel yet.";
pub const JOINED: &str = "✅ Joined!";
pub const WELCOME: &str = "✅ You're in! Send a link to get started.";
pub const REQUEST_EXPIRED: &str = "⌛ That request expired, send the link again.";

pub const DOWNLOAD_FAILED: &str = "❌ Couldn't download that — post may be private, removed, or too large.";
/// Nothing is wrong with the link, so the usual message would mislead.
pub const SITE_REFUSES: &str = "🚧 The site is refusing our server at the moment. Please try again later.";
pub const WHOLE_LIST: &str =
    "📃 That link leads to a whole list. Please send the link of a single post, video or song.";
pub const TOOK_TOO_LONG: &str = "⏱️ This download took too long, so it was stopped. You can try again later.";
pub const DISK_FULL: &str = "💾 The server is low on disk space right now. Please try again later.";
pub const INTERNAL_PROBLEM: &str = "⚠️ Something went wrong on our side. Please try again later.";
pub const CANCELLED: &str = "🛑 This download was cancelled.";

pub fn site_off(label: &str) -> String {
    format!("🚫 Downloads from {label} are switched off right now.")
}

pub fn too_large(limit: u64) -> String {
    format!("❌ This file is larger than the {} limit.", human_bytes(limit))
}

pub fn start(message: &str, gate: bool) -> String {
    if gate { format!("{message} You need to be a member of our channel to use this bot.") } else { message.to_owned() }
}

/// Under every file: which bot sent it and where it came from.
pub fn caption(username: &str, url: &str) -> String {
    let source = format!("🔗 {url}");
    let bot = format!("📥 via @{username}");
    match (username.is_empty(), crate::util::telegram_len(url) > 900) {
        (true, false) => source,
        (false, false) => format!("{bot}\n{source}"),
        // Telegram refuses captions beyond 1024 characters.
        (true, true) => "🔗".to_owned(),
        (false, true) => bot,
    }
}

pub fn link_button(minutes: u32) -> String {
    format!("⬇️ Direct link ({})", human_minutes(minutes))
}

pub fn links_message(minutes: u32) -> String {
    format!("⬇️ Direct links for this post. They work for {}.", human_minutes(minutes))
}

/// For files Telegram doesn't take.
pub fn only_links_message(size: u64, count: usize, limit: u64, minutes: u32) -> String {
    let limit = human_bytes(limit);
    let time = human_minutes(minutes);
    if count == 1 {
        format!(
            "📦 This file is {}, and Telegram only takes up to {limit}. Download it with this link instead. It works for {time}.",
            human_bytes(size)
        )
    } else {
        format!(
            "📦 These {count} files are too big for Telegram, which only takes up to {limit}. Download them with these links instead. They work for {time}."
        )
    }
}

pub fn refused_message(minutes: u32) -> String {
    format!(
        "⚠️ Telegram didn't accept this one. Download it with the direct link instead. It works for {}.",
        human_minutes(minutes)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions() {
        assert_eq!(caption("bot", "https://x.com/a"), "📥 via @bot\n🔗 https://x.com/a");
        assert_eq!(caption("", "https://x.com/a"), "🔗 https://x.com/a");
        assert_eq!(caption("bot", &"x".repeat(2000)), "📥 via @bot");
    }

    #[test]
    fn start_message_mentions_the_channel_only_with_a_gate() {
        assert_eq!(start("👋 Hi.", true), "👋 Hi. You need to be a member of our channel to use this bot.");
        assert_eq!(start("👋 Hi.", false), "👋 Hi.");
    }

    #[test]
    fn link_texts() {
        assert_eq!(link_button(120), "⬇️ Direct link (2 hours)");
        assert!(
            only_links_message(3 << 30, 1, 2000 << 20, 120)
                .contains("This file is 3 GB, and Telegram only takes up to 2 GB.")
        );
        assert!(only_links_message(0, 3, 2000 << 20, 120).starts_with("📦 These 3 files"));
    }
}
