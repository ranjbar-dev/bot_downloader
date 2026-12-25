//! Live updates for the dashboard as server-sent events.
//!
//! Once a second this looks at what the page shows and sends whatever has
//! changed. That is simple, never misses anything, and cheap enough for the few
//! admins there are.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::HeaderName;
use axum::response::IntoResponse;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::Stream;
use futures_util::stream;
use serde::Deserialize;

use crate::app::App;
use crate::engine::Engine;
use crate::web::Failure;
use crate::web::auth::Admin;

const EVERY: Duration = Duration::from_secs(1);
/// Slower things are looked at every so many rounds.
const HEALTH_ROUNDS: u32 = 5;
/// The connection ends now and then, so that a session that has ended doesn't
/// keep receiving; the browser reconnects by itself.
const ROUNDS: u32 = 600;

#[derive(Deserialize)]
pub struct Want {
    /// Also send log lines after this one.
    logs: Option<u64>,
}

struct Watch {
    app: Arc<App>,
    clock: tokio::time::Interval,
    round: u32,
    log: Option<u64>,
    queue: String,
    health: String,
    broadcasts: String,
}

pub async fn events(
    State(app): State<Arc<App>>,
    _: Admin,
    Query(want): Query<Want>,
) -> Result<impl IntoResponse, Failure> {
    let watch = Watch {
        app,
        clock: tokio::time::interval(EVERY),
        round: 0,
        log: want.logs,
        queue: String::new(),
        health: String::new(),
        broadcasts: String::new(),
    };
    // Tells nginx to pass every event on at once.
    let headers = [(HeaderName::from_static("x-accel-buffering"), "no")];
    Ok((headers, Sse::new(watch.into_events()).keep_alive(KeepAlive::default())))
}

impl Watch {
    fn into_events(self) -> impl Stream<Item = Result<Event, Infallible>> {
        stream::unfold((self, Vec::new()), |(mut watch, mut ready)| async move {
            loop {
                if let Some(event) = ready.pop() {
                    return Some((Ok(event), (watch, ready)));
                }
                if watch.round >= ROUNDS {
                    return None;
                }
                let stop = watch.app.shutdown.clone();
                tokio::select! {
                    () = stop.cancelled() => return None,
                    _ = watch.clock.tick() => {}
                }
                ready = watch.look().await;
                ready.reverse();
                watch.round += 1;
            }
        })
    }

    async fn look(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        if let Ok(queue) = Engine::open_jobs(&self.app).await {
            changed(&mut events, "queue", &queue, &mut self.queue);
        }
        if self.round.is_multiple_of(HEALTH_ROUNDS) {
            changed(&mut events, "health", &super::overview::health(&self.app).await, &mut self.health);
        }
        if let Ok(broadcasts) = self.app.db.broadcasts(20).await {
            changed(&mut events, "broadcasts", &broadcasts, &mut self.broadcasts);
        }
        if let Some(after) = self.log {
            let lines = self.app.logs.after(after);
            if let Some(last) = lines.last() {
                self.log = Some(last.id);
                changed(&mut events, "log", &lines, &mut String::new());
            }
        }
        events
    }
}

fn changed(events: &mut Vec<Event>, name: &str, value: &impl serde::Serialize, last: &mut String) {
    if let Ok(text) = serde_json::to_string(value)
        && text != *last
    {
        events.push(Event::default().event(name).data(&text));
        *last = text;
    }
}
