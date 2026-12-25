//! igsave: a Telegram bot that downloads media from links, hands out direct
//! download links, and has a dashboard for its admin.
//!
//! See docs/design.md for how the parts fit together.

pub mod app;
pub mod bot;
pub mod broadcast;
pub mod cache;
pub mod cli;
pub mod config;
pub mod cookies;
pub mod engine;
pub mod exit;
pub mod links;
pub mod logs;
pub mod maintenance;
pub mod media;
pub mod platform;
pub mod process;
pub mod settings;
pub mod store;
pub mod telegram;
pub mod util;
pub mod web;
pub mod ytdlp;
