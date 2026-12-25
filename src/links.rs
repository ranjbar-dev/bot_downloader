//! Direct download links: https://<public address>/d/<token>/<file name>.
//!
//! The token is random and is all that matters; the file name in the address
//! only makes the link readable. A link ends a fixed time after the user got
//! it, and its files stay on disk at least that long.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

use crate::settings::SettingsStore;
use crate::store::{Db, FileEntry, LinkRow, NewLink};
use crate::util::{now, random_token};

/// 144 bits, far beyond guessing.
const TOKEN_BYTES: usize = 18;

/// Characters that may appear in a path as they are.
const PATH: &AsciiSet =
    &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~').remove(b'(').remove(b')').remove(b',');

pub struct Links {
    db: Db,
    settings: SettingsStore,
    public_url: String,
}

impl Links {
    pub const fn new(db: Db, settings: SettingsStore, public_url: String) -> Self {
        Self { db, settings, public_url }
    }

    /// Creates one link per file and returns the addresses in the same order.
    pub async fn issue(&self, job_id: i64, entry: &FileEntry) -> anyhow::Result<Vec<String>> {
        let mut links = Vec::with_capacity(entry.items.len());
        for item in &entry.items {
            links.push(NewLink {
                token: random_token(TOKEN_BYTES)?,
                job_id,
                file_key: entry.key.clone(),
                file: item.file.clone(),
                name: item.name.clone(),
                bytes: item.bytes,
            });
        }
        let addresses = links.iter().map(|link| self.address(&link.token, &link.name)).collect();
        let now = now();
        let until = now + self.settings.get().link_seconds();
        self.db.add_links(links, now, until).await?;
        self.db.extend_file(entry.key.clone(), until).await?;
        Ok(addresses)
    }

    /// Starts the clock anew, now that the user has received the link.
    pub async fn restart(&self, job_id: i64, key: &str) -> anyhow::Result<()> {
        let now = now();
        let until = now + self.settings.get().link_seconds();
        self.db.extend_file(key.to_owned(), until).await?;
        self.db.restart_links(job_id, now, until).await?;
        Ok(())
    }

    fn address(&self, token: &str, name: &str) -> String {
        format!("{}/d/{token}/{}", self.public_url, encode_name(name))
    }

    pub fn address_of(&self, link: &LinkRow) -> String {
        self.address(&link.token, &link.name)
    }
}

pub fn encode_name(name: &str) -> String {
    utf8_percent_encode(name, PATH).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_in_addresses() {
        assert_eq!(encode_name("A video (2).mp4"), "A%20video%20(2).mp4");
        assert_eq!(encode_name("50% off? #1/2.mp4"), "50%25%20off%3F%20%231%2F2.mp4");
        assert_eq!(encode_name("سلام.mp4"), "%D8%B3%D9%84%D8%A7%D9%85.mp4");
    }
}
