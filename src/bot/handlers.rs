//! What happens when someone writes to the bot or presses a button.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};
use tracing::{error, warn};

use super::gate::{Gate, Verdict, Waiting};
use super::{Session, text};
use crate::app::App;
use crate::engine::{Engine, Origin};
use crate::platform::{self, Site};
use crate::store::Person;
use crate::telegram::{CallbackQuery, Message, SendOptions, Update, User};
use crate::util::now;

const CHECK_JOIN: &str = "check_join";
/// Most links taken from a single message.
const LINKS_PER_MESSAGE: usize = 20;

pub async fn handle(app: Arc<App>, session: Arc<Session>, update: Update) {
    let result = if let Some(message) = update.message {
        on_message(&app, &session, message).await
    } else if let Some(query) = update.callback_query {
        on_button(&app, &session, query).await
    } else if let Some(change) = update.chat_member {
        Gate::record(&app, change).await
    } else {
        Ok(())
    };
    if let Err(error) = result {
        error!(update = update.update_id, error = format!("{error:#}"), "can't handle an update");
    }
}

async fn on_message(app: &Arc<App>, session: &Session, message: Message) -> anyhow::Result<()> {
    let Some(user) = message.from.as_ref().filter(|user| !user.is_bot) else {
        return Ok(());
    };
    let banned = app.db.touch_user(person(user), now()).await?;
    let content = message.text.as_deref().unwrap_or_default();
    let is_start = is_command(content, "start");
    let links = if is_start { Vec::new() } else { find_links(content) };
    if banned {
        if (is_start || !links.is_empty()) && app.gate.reminder.due(user.id) {
            reply(app, session, &message, text::BANNED, None).await;
        }
        return Ok(());
    }
    if is_start {
        let settings = app.settings.get();
        let buttons = settings.gate_enabled.then(|| join_buttons(&settings.gate_invite_link));
        reply(app, session, &message, &text::start(&settings.start_message, settings.gate_enabled), buttons).await;
        return Ok(());
    }
    for link in links {
        on_link(app, session, &message, user.id, &link).await?;
    }
    Ok(())
}

async fn on_link(app: &Arc<App>, session: &Session, message: &Message, user_id: i64, link: &str) -> anyhow::Result<()> {
    let settings = app.settings.get();
    let Some(site) = platform::find(link) else {
        reply(app, session, message, text::UNSUPPORTED, None).await;
        return Ok(());
    };
    if !settings.site_enabled(site.name) {
        reply(app, session, message, &text::site_off(site.label), None).await;
        return Ok(());
    }
    match Gate::check(app, session, user_id).await? {
        Verdict::Open => {}
        Verdict::Unknown => {
            reply(app, session, message, text::GATE_PROBLEM, None).await;
            return Ok(());
        }
        Verdict::Closed => {
            let waiting = Waiting { chat_id: message.chat.id, message_id: message.message_id, url: link.to_owned() };
            app.gate.hold(user_id, waiting);
            if app.gate.reminder.due(user_id) {
                let buttons = join_buttons(&settings.gate_invite_link);
                reply(app, session, message, text::JOIN_FIRST, Some(buttons)).await;
            }
            return Ok(());
        }
    }
    let window = Duration::from_secs(u64::from(settings.rate_limit_minutes) * 60);
    if !app.rate_limiter.allow(user_id, settings.rate_limit_count, window) {
        reply(app, session, message, text::SLOW_DOWN, None).await;
        return Ok(());
    }
    start(app, session, user_id, message.chat.id, message.message_id, link, site).await
}

async fn start(
    app: &Arc<App>,
    session: &Session,
    user_id: i64,
    chat_id: i64,
    message_id: i64,
    link: &str,
    site: &Site,
) -> anyhow::Result<()> {
    let origin = Origin { user_id, chat_id, message_id };
    Engine::accept(app, session, origin, link, site).await?;
    Ok(())
}

async fn on_button(app: &Arc<App>, session: &Session, query: CallbackQuery) -> anyhow::Result<()> {
    let banned = app.db.touch_user(person(&query.from), now()).await?;
    if banned {
        answer(session, &query, text::BANNED, true).await;
        return Ok(());
    }
    if query.data.as_deref() != Some(CHECK_JOIN) {
        // Menus of older versions: quality, delivery, stories.
        answer(session, &query, text::REQUEST_EXPIRED, true).await;
        return Ok(());
    }
    let user_id = query.from.id;
    match Gate::check(app, session, user_id).await? {
        Verdict::Unknown => answer(session, &query, text::GATE_PROBLEM, true).await,
        Verdict::Closed => answer(session, &query, text::NOT_JOINED, true).await,
        Verdict::Open => {
            let waiting = app.gate.release(user_id);
            let site = waiting.as_ref().and_then(|waiting| platform::find(&waiting.url));
            if let (Some(waiting), Some(site)) = (waiting, site) {
                answer(session, &query, text::JOINED, false).await;
                start(app, session, user_id, waiting.chat_id, waiting.message_id, &waiting.url, site).await?;
            } else {
                answer(session, &query, text::WELCOME, true).await;
            }
        }
    }
    Ok(())
}

async fn reply(app: &App, session: &Session, message: &Message, text: &str, buttons: Option<Value>) {
    let options = SendOptions { reply_to: Some(message.message_id), buttons, ..SendOptions::default() };
    app.telegram.say(session, message.chat.id, text, &options).await;
}

async fn answer(session: &Session, query: &CallbackQuery, text: &str, alert: bool) {
    if let Err(error) = session.api.answer_callback(&query.id, text, alert).await {
        warn!(%error, "can't answer a button press");
    }
}

fn join_buttons(invite_link: &str) -> Value {
    json!([
        [{"text": text::JOIN_BUTTON, "url": invite_link}],
        [{"text": text::JOINED_BUTTON, "callback_data": CHECK_JOIN}],
    ])
}

fn person(user: &User) -> Person {
    Person {
        id: user.id,
        username: user.username.clone(),
        name: user.full_name(),
        language: user.language_code.clone(),
    }
}

/// "/start", "/start payload" and "/start@this_bot".
fn is_command(text: &str, command: &str) -> bool {
    text.split_whitespace()
        .next()
        .and_then(|word| word.strip_prefix('/'))
        .is_some_and(|word| word.split('@').next() == Some(command))
}

fn find_links(text: &str) -> Vec<String> {
    static LINK: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"https?://\S+").ok());
    let mut links: Vec<String> = Vec::new();
    for found in LINK.iter().flat_map(|link| link.find_iter(text)) {
        // Punctuation after a link belongs to the sentence around it.
        let mut link = found.as_str().trim_end_matches(['.', ',', ';', '!', '"', '\'', '>', '»', '”']);
        if link.ends_with(')') && !link.contains('(') {
            link = link.trim_end_matches(')');
        }
        if !links.iter().any(|known| known == link) {
            links.push(link.to_owned());
        }
        if links.len() == LINKS_PER_MESSAGE {
            break;
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_commands() {
        assert!(is_command("/start", "start"));
        assert!(is_command("/start abc", "start"));
        assert!(is_command("/start@my_bot", "start"));
        assert!(!is_command("/started", "start"));
        assert!(!is_command("start", "start"));
        assert!(!is_command("", "start"));
    }

    #[test]
    fn finds_links_in_text() {
        assert_eq!(
            find_links(
                "look: https://x.com/a/status/1?s=46, and (https://youtu.be/b). http://x.com/c https://youtu.be/b"
            ),
            ["https://x.com/a/status/1?s=46", "https://youtu.be/b", "http://x.com/c"]
        );
        assert_eq!(find_links("https://e.org/a_(b)"), ["https://e.org/a_(b)"]);
        assert_eq!(find_links("no links here"), [""; 0]);
        let many: Vec<_> = (0..50).map(|number| format!("https://x.com/{number}")).collect();
        assert_eq!(find_links(&many.join(" ")).len(), LINKS_PER_MESSAGE);
    }
}
