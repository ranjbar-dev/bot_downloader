//! cookies.txt files, one per site, for posts that need a login.

use std::path::{Path, PathBuf};

use anyhow::bail;

use crate::platform;

pub struct Cookies {
    dir: PathBuf,
}

impl Cookies {
    pub const fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn path(&self, site: &str) -> PathBuf {
        self.dir.join(format!("{site}.txt"))
    }

    /// When the cookies of a site were last changed, or None without any.
    pub fn changed_at(&self, site: &str) -> Option<i64> {
        let changed = std::fs::metadata(self.path(site)).ok()?.modified().ok()?;
        let since = changed.duration_since(std::time::UNIX_EPOCH).ok()?;
        i64::try_from(since.as_secs()).ok()
    }

    pub async fn save(&self, site: &str, text: &str) -> anyhow::Result<()> {
        if platform::by_name(site).is_none() {
            bail!("There is no such site.");
        }
        let text = tidy(text)?;
        let target = self.path(site);
        let fresh = target.with_extension("new");
        let _ = tokio::fs::remove_file(&fresh).await;
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&fresh).await?;
        tokio::io::AsyncWriteExt::write_all(&mut file, text.as_bytes()).await?;
        file.sync_all().await?;
        tokio::fs::rename(&fresh, &target).await?;
        Ok(())
    }

    pub async fn remove(&self, site: &str) -> std::io::Result<()> {
        if platform::by_name(site).is_none() {
            return Ok(());
        }
        match tokio::fs::remove_file(self.path(site)).await {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// yt-dlp writes to the file it's given, so every job gets its own copy.
    pub async fn copy_for_job(&self, site: &str, work_dir: &Path) -> std::io::Result<Option<PathBuf>> {
        let copy = work_dir.join("cookies.txt");
        match tokio::fs::copy(self.path(site), &copy).await {
            Ok(_) => Ok(Some(copy)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// Checks that this really is a cookies.txt file and adds the first line that
/// yt-dlp insists on.
fn tidy(text: &str) -> anyhow::Result<String> {
    const HEADER: &str = "# Netscape HTTP Cookie File";
    let lines: Vec<_> = text.lines().map(|line| line.trim_end_matches('\r')).collect();
    let is_cookie =
        |line: &str| (!line.starts_with('#') || line.starts_with("#HttpOnly_")) && line.split('\t').count() == 7;
    if !lines.iter().any(|line| is_cookie(line)) {
        bail!("That isn't a cookies.txt file. Export it with a browser extension in \"Netscape\" format.");
    }
    let mut tidy = String::from(HEADER);
    tidy.push('\n');
    for line in lines.iter().filter(|line| is_cookie(line)) {
        tidy.push_str(line);
        tidy.push('\n');
    }
    Ok(tidy)
}

#[cfg(test)]
mod tests {
    use super::*;

    const COOKIE: &str = ".x.com\tTRUE\t/\tTRUE\t1893456000\tauth\tsecret";

    #[test]
    fn accepts_only_cookie_files() {
        assert!(tidy("{\"json\": true}").is_err());
        assert!(tidy("").is_err());
        let text = tidy(&format!("# comment\r\n{COOKIE}\r\n#HttpOnly_{COOKIE}\r\njunk")).unwrap();
        assert_eq!(text, format!("# Netscape HTTP Cookie File\n{COOKIE}\n#HttpOnly_{COOKIE}\n"));
    }

    #[tokio::test]
    async fn stores_copies_and_removes() {
        let dir = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let cookies = Cookies::new(dir.path().to_owned());
        assert!(cookies.copy_for_job("x", work.path()).await.unwrap().is_none());
        assert!(cookies.save("../evil", COOKIE).await.is_err());
        cookies.save("x", COOKIE).await.unwrap();
        cookies.save("x", COOKIE).await.unwrap();
        assert!(cookies.changed_at("x").is_some());
        let copy = cookies.copy_for_job("x", work.path()).await.unwrap().unwrap();
        assert!(std::fs::read_to_string(copy).unwrap().contains("secret"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(cookies.path("x")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        cookies.remove("x").await.unwrap();
        cookies.remove("x").await.unwrap();
        assert!(cookies.changed_at("x").is_none());
    }
}
