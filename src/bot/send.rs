//! Sends finished downloads into the chat, with a direct link on each file.

use std::time::Duration;

use serde_json::{Value, json};
use tracing::warn;

use super::{Session, text};
use crate::app::App;
use crate::media::MediaKind;
use crate::store::{FileEntry, FileItem, JobRow};
use crate::telegram::{ApiError, MediaFields, SendOptions};
use crate::util::shorten;

/// Most files an album may have.
const ALBUM: usize = 10;
/// Bigger pictures have to be sent as files.
const PHOTO_LIMIT: u64 = 10 << 20;
/// Telegram answers when it has the whole file, which takes a while for 2 GB.
const UPLOAD_LIMIT: Duration = Duration::from_secs(40 * 60);
/// Our Bot API server restarts itself now and then to free memory.
const PAUSES: [Duration; 3] = [Duration::from_secs(5), Duration::from_secs(15), Duration::from_secs(40)];
/// Buttons per message; Telegram allows 100.
const BUTTONS: usize = 60;

pub enum Delivery {
    Complete,
    /// Telegram refused the files, so the user got only the links.
    LinkOnly(String),
    /// The user can't be reached at all.
    Unreachable(ApiError),
}

/// `links` has one address per item of `entry`, in the same order.
pub async fn deliver(app: &App, session: &Session, job: &JobRow, entry: &FileEntry, links: &[String]) -> Delivery {
    let Some(chat_id) = job.chat_id else {
        return Delivery::Complete;
    };
    let sender = Sender {
        app,
        session,
        chat_id,
        dir: app.cache.dir(&entry.key),
        caption: text::caption(&session.username, &job.url),
        minutes: app.settings.get().link_minutes,
    };
    let limit = app.telegram_limit(&app.settings.get());
    let files: Vec<File<'_>> = entry.items.iter().zip(links).map(|(item, link)| File { item, link }).collect();
    let (small, big): (Vec<_>, Vec<_>) = files.iter().copied().partition(|file| file.item.bytes <= limit);

    match sender.send_all(&small).await {
        Ok(()) => {}
        Err(error) if error.is_unreachable_person() => return Delivery::Unreachable(error),
        Err(error) => {
            warn!(job = job.id, %error, "Telegram refused the files, sending links instead");
            let message = text::refused_message(sender.minutes);
            return match sender.send_links(&message, &files).await {
                Ok(()) => Delivery::LinkOnly(error.to_string()),
                Err(second) => Delivery::Unreachable(second),
            };
        }
    }
    if !big.is_empty() {
        let size = big.iter().map(|file| file.item.bytes).max().unwrap_or(0);
        let message = format!(
            "{}\n🔗 {}",
            text::only_links_message(size, big.len(), limit, sender.minutes),
            shorten(&job.url, 900)
        );
        if let Err(error) = sender.send_links(&message, &big).await {
            return Delivery::Unreachable(error);
        }
    }
    Delivery::Complete
}

#[derive(Clone, Copy)]
struct File<'a> {
    item: &'a FileItem,
    link: &'a str,
}

struct Sender<'a> {
    app: &'a App,
    session: &'a Session,
    chat_id: i64,
    dir: std::path::PathBuf,
    caption: String,
    minutes: u32,
}

impl Sender<'_> {
    async fn send_all(&self, files: &[File<'_>]) -> Result<(), ApiError> {
        if let [file] = files {
            return self.send_single(*file, true, true).await;
        }
        // Music can't share an album with pictures, and big pictures can't be
        // in one at all.
        let in_album = |file: &File<'_>| match file.item.kind {
            MediaKind::Video => true,
            MediaKind::Photo => file.item.bytes <= PHOTO_LIMIT,
            MediaKind::Audio => false,
        };
        let (album, others): (Vec<_>, Vec<_>) = files.iter().copied().partition(in_album);
        let mut first = true;
        for chunk in album.chunks(ALBUM) {
            match chunk {
                [file] => self.send_single(*file, first, false).await?,
                files => self.send_album(files, first).await?,
            }
            first = false;
        }
        for file in others {
            self.send_single(file, first, false).await?;
            first = false;
        }
        if !files.is_empty() {
            // Albums can't have buttons, so the links follow in a message.
            self.send_links(&text::links_message(self.minutes), files).await?;
        }
        Ok(())
    }

    async fn send_single(&self, file: File<'_>, with_caption: bool, with_button: bool) -> Result<(), ApiError> {
        let item = file.item;
        let as_photo = item.kind == MediaKind::Photo && item.bytes <= PHOTO_LIMIT;
        let result = self.send_as(file, as_photo, with_caption, with_button).await;
        match result {
            // Extreme shapes and odd formats only work as plain files.
            Err(error) if as_photo && error.is_bad_photo() => {
                self.send_as(file, false, with_caption, with_button).await
            }
            result => result,
        }
    }

    async fn send_as(
        &self,
        file: File<'_>,
        as_photo: bool,
        with_caption: bool,
        with_button: bool,
    ) -> Result<(), ApiError> {
        let item = file.item;
        let mut media = self.session.api.media();
        let source = media.file(&self.dir.join(&item.file));
        media.set("chat_id", self.chat_id);
        if with_caption {
            media.set("caption", item.caption.clone().unwrap_or_else(|| self.caption.clone()));
        }
        if with_button {
            let button = json!([[{"text": text::link_button(self.minutes), "url": file.link}]]);
            media.set("reply_markup", json!({"inline_keyboard": button}));
        }
        let method = match item.kind {
            MediaKind::Photo if as_photo => {
                media.set("photo", source);
                "sendPhoto"
            }
            MediaKind::Photo => {
                media.set("document", source);
                "sendDocument"
            }
            MediaKind::Audio => {
                media.set("audio", source);
                media.set_some("duration", item.duration);
                media.set_some("title", item.title.as_deref().map(|title| shorten(title, 60)));
                media.set_some("performer", item.performer.as_deref().map(|name| shorten(name, 60)));
                "sendAudio"
            }
            MediaKind::Video => {
                media.set("video", source);
                for (name, value) in self.video_details(item, &mut media) {
                    media.set(name, value);
                }
                "sendVideo"
            }
        };
        self.send(method, &media).await
    }

    async fn send_album(&self, files: &[File<'_>], with_caption: bool) -> Result<(), ApiError> {
        let mut media = self.session.api.media();
        let mut list = Vec::with_capacity(files.len());
        for (index, file) in files.iter().enumerate() {
            let item = file.item;
            let source = media.file(&self.dir.join(&item.file));
            let mut entry = if item.kind == MediaKind::Photo {
                json!({"type": "photo", "media": source})
            } else {
                let mut entry = json!({"type": "video", "media": source});
                for (name, value) in self.video_details(item, &mut media) {
                    entry[name] = value;
                }
                entry
            };
            // Telegram shows the caption of the first file under the album.
            if with_caption && index == 0 {
                entry["caption"] = item.caption.clone().unwrap_or_else(|| self.caption.clone()).into();
            }
            list.push(entry);
        }
        media.set("chat_id", self.chat_id);
        media.set("media", Value::Array(list));
        self.send("sendMediaGroup", &media).await
    }

    /// Without these, apps show the video as a square of unknown length.
    fn video_details(&self, item: &FileItem, media: &mut MediaFields) -> Vec<(&'static str, Value)> {
        let mut details = vec![("supports_streaming", Value::Bool(true))];
        details.extend(item.width.map(|width| ("width", width.into())));
        details.extend(item.height.map(|height| ("height", height.into())));
        details.extend(item.duration.map(|duration| ("duration", duration.into())));
        details.extend(item.thumb.as_ref().map(|thumb| ("thumbnail", media.file(&self.dir.join(thumb)).into())));
        details
    }

    async fn send_links(&self, message: &str, files: &[File<'_>]) -> Result<(), ApiError> {
        for (page, files) in files.chunks(BUTTONS).enumerate() {
            let options = SendOptions {
                buttons: Some(link_buttons(files, page * BUTTONS, self.minutes)),
                ..SendOptions::default()
            };
            self.app
                .telegram
                .flood
                .patiently(|| self.session.api.send_message(self.chat_id, message, &options))
                .await?;
        }
        Ok(())
    }

    async fn send(&self, method: &'static str, media: &MediaFields) -> Result<(), ApiError> {
        let mut pauses = PAUSES.iter();
        loop {
            let result =
                self.app.telegram.flood.patiently(|| self.session.api.send_media(method, media, UPLOAD_LIMIT)).await;
            match result {
                Err(error) if error.is_temporary() => match pauses.next() {
                    Some(pause) => {
                        warn!(%error, "sending again in a moment");
                        tokio::time::sleep(*pause).await;
                    }
                    None => return Err(error),
                },
                result => return result,
            }
        }
    }
}

/// One wide button per file if there are few, else a grid of numbers.
fn link_buttons(files: &[File<'_>], offset: usize, minutes: u32) -> Value {
    if let ([file], 0) = (files, offset) {
        return json!([[{"text": text::link_button(minutes), "url": file.link}]]);
    }
    let few = files.len() <= 5 && offset == 0;
    let buttons: Vec<_> = files
        .iter()
        .enumerate()
        .map(|(index, file)| {
            let number = offset + index + 1;
            let label = if few {
                format!("⬇️ {number}. {}", shorten(&file.item.name, 40))
            } else {
                format!("⬇️ {number}")
            };
            json!({"text": label, "url": file.link})
        })
        .collect();
    buttons.chunks(if few { 1 } else { 4 }).map(|row| Value::Array(row.to_vec())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str) -> FileItem {
        FileItem {
            file: "001-a.mp4".into(),
            name: name.into(),
            kind: MediaKind::Video,
            bytes: 1,
            title: None,
            performer: None,
            duration: None,
            width: None,
            height: None,
            thumb: None,
            caption: None,
        }
    }

    #[test]
    fn buttons_fit_the_number_of_files() {
        let item = item("A video.mp4");
        let file = File { item: &item, link: "https://b/d/t/a.mp4" };
        assert_eq!(
            link_buttons(&[file], 0, 120),
            json!([[{"text": "⬇️ Direct link (2 hours)", "url": "https://b/d/t/a.mp4"}]])
        );
        let few = link_buttons(&[file; 3], 0, 120);
        assert_eq!(few.as_array().unwrap().len(), 3);
        assert_eq!(few[2][0]["text"], "⬇️ 3. A video.mp4");
        let many = link_buttons(&[file; 9], 0, 120);
        assert_eq!(many.as_array().unwrap().len(), 3);
        assert_eq!(many[2][0]["text"], "⬇️ 9");
        assert_eq!(link_buttons(&[file], 60, 120)[0][0]["text"], "⬇️ 61");
    }
}
