//! Finished downloads that are still on disk.

use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::{Db, DbResult};
use crate::media::MediaKind;

/// One file of a download, as stored in the cache directory.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileItem {
    /// Name on disk, plain ASCII.
    pub file: String,
    /// Readable name for the person who downloads it.
    pub name: String,
    pub kind: MediaKind,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Preview picture next to the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb: Option<String>,
    /// Replaces the usual caption, e.g. for profile cards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FileEntry {
    pub key: String,
    pub url: String,
    pub provider: String,
    pub title: Option<String>,
    pub items: Vec<FileItem>,
    pub bytes: u64,
    pub created_at: i64,
    pub expires_at: i64,
}

const COLUMNS: &str = "key, url, provider, title, items, bytes, created_at, expires_at";

fn read(row: &Row<'_>) -> rusqlite::Result<(FileEntry, String)> {
    let entry = FileEntry {
        key: row.get(0)?,
        url: row.get(1)?,
        provider: row.get(2)?,
        title: row.get(3)?,
        items: Vec::new(),
        bytes: row.get(5)?,
        created_at: row.get(6)?,
        expires_at: row.get(7)?,
    };
    Ok((entry, row.get(4)?))
}

fn with_items((mut entry, items): (FileEntry, String)) -> DbResult<FileEntry> {
    entry.items = serde_json::from_str(&items)?;
    Ok(entry)
}

impl Db {
    pub async fn save_file(&self, entry: FileEntry) -> DbResult<()> {
        self.run(move |db| {
            db.execute(
                &format!("INSERT OR REPLACE INTO files ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"),
                params![
                    entry.key,
                    entry.url,
                    entry.provider,
                    entry.title,
                    serde_json::to_string(&entry.items)?,
                    entry.bytes,
                    entry.created_at,
                    entry.expires_at
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn file(&self, key: String) -> DbResult<Option<FileEntry>> {
        self.run(move |db| {
            db.prepare_cached(&format!("SELECT {COLUMNS} FROM files WHERE key = ?"))?
                .query_row([key], read)
                .optional()?
                .map(with_items)
                .transpose()
        })
        .await
    }

    /// Everything on disk, oldest first.
    pub async fn files(&self) -> DbResult<Vec<FileEntry>> {
        self.run(|db| {
            db.prepare_cached(&format!("SELECT {COLUMNS} FROM files ORDER BY created_at, key"))?
                .query_map([], read)?
                .map(|row| with_items(row?))
                .collect()
        })
        .await
    }

    /// Keeps the files at least until `until`.
    pub async fn extend_file(&self, key: String, until: i64) -> DbResult<()> {
        self.run(move |db| {
            db.execute("UPDATE files SET expires_at = max(expires_at, ?2) WHERE key = ?1", params![key, until])?;
            Ok(())
        })
        .await
    }

    pub async fn forget_file(&self, key: String) -> DbResult<()> {
        self.run(move |db| {
            db.execute("DELETE FROM files WHERE key = ?", [key])?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stores_files_with_their_details() {
        let db = Db::in_memory();
        let item = FileItem {
            file: "001-a.mp4".into(),
            name: "A title.mp4".into(),
            kind: MediaKind::Video,
            bytes: 10,
            title: Some("A title".into()),
            performer: None,
            duration: Some(3),
            width: Some(640),
            height: Some(360),
            thumb: None,
            caption: None,
        };
        let entry = FileEntry {
            key: "k".into(),
            url: "https://x.com/a".into(),
            provider: "x".into(),
            title: item.title.clone(),
            items: vec![item.clone()],
            bytes: 10,
            created_at: 1,
            expires_at: 100,
        };
        db.save_file(entry).await.unwrap();
        db.extend_file("k".into(), 50).await.unwrap();
        assert_eq!(db.file("k".into()).await.unwrap().unwrap().expires_at, 100);
        db.extend_file("k".into(), 150).await.unwrap();
        let entry = db.file("k".into()).await.unwrap().unwrap();
        assert_eq!((entry.expires_at, entry.items), (150, vec![item]));
        assert_eq!(db.files().await.unwrap().len(), 1);
        db.forget_file("k".into()).await.unwrap();
        assert!(db.file("k".into()).await.unwrap().is_none());
    }
}
