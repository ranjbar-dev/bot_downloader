//! Runs the whole program against a mock Telegram server and a stand-in for
//! yt-dlp. Needs ffmpeg, and DNS for the public address check.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "tests")]
#![cfg(unix)]

mod bot;
mod dashboard;
mod setup;
mod telegram;
