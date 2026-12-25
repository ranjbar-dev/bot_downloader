//! Starts and stops a complete bot in a temporary directory.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use igsave::app::App;
use igsave::config::Config;
use igsave::logs::LogBuffer;
use igsave::settings::Settings;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::telegram::{TOKEN, Telegram};

pub const CHANNEL: i64 = -1_001_234_567_890;
pub const INVITE: &str = "https://t.me/test_channel";

/// Two seconds of test picture and tone, with the index at the end of the file.
static CLIP: LazyLock<PathBuf> = LazyLock::new(|| {
    let dir = std::env::temp_dir().join(format!("igsave-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let clip = dir.join("clip.mp4");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=duration=2:size=640x360:rate=10"])
        .args(["-f", "lavfi", "-i", "sine=duration=2", "-pix_fmt", "yuv420p", "-shortest"])
        .arg(&clip)
        .status()
        .expect("ffmpeg is needed for the tests");
    assert!(made.success());
    let picture = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=red:size=64x64", "-frames:v", "1"])
        .arg(dir.join("picture.jpg"))
        .status()
        .unwrap();
    assert!(picture.success());
    clip
});

pub struct Bot {
    pub app: Arc<App>,
    pub telegram: Telegram,
    pub address: String,
    pub http: reqwest::Client,
    dir: Arc<tempfile::TempDir>,
    server: String,
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<anyhow::Result<()>>>,
}

impl Bot {
    /// `script` is the body of a shell script that plays yt-dlp. It can use
    /// $OUT (the target directory), $LINK, $CLIP, $PICTURE, $STATE (a
    /// directory that survives restarts) and `report FILE TITLE`.
    pub async fn start(script: &str) -> Self {
        let (telegram, server) = Telegram::start(0).await;
        let dir = Arc::new(tempfile::tempdir().unwrap());
        write_ytdlp(dir.path(), script);
        Self::launch(telegram, server, dir).await
    }

    async fn launch(telegram: Telegram, server: String, dir: Arc<tempfile::TempDir>) -> Self {
        let data = dir.path().join("data");
        let ytdlp = dir.path().join("yt-dlp");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let values = HashMap::from([
            ("DATA_DIR", data.display().to_string()),
            ("PUBLIC_URL", address.clone()),
            ("BOT_API_URL", server.clone()),
            ("BOT_TOKEN", TOKEN.to_owned()),
            ("GATE_CHANNEL", CHANNEL.to_string()),
            ("GATE_INVITE_LINK", INVITE.to_owned()),
            ("YTDLP_PATH", ytdlp.display().to_string()),
        ]);
        let config = Config::from_lookup(|key| values.get(key).cloned()).unwrap();
        let app = App::open(config, LogBuffer::default()).await.unwrap();
        // The directory for temporary files is often a small disk in memory.
        let mut settings = (*app.settings.get()).clone();
        settings.min_free_mb = 500;
        app.settings.save(settings).await.unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(app.clone().run_until(listener, async {
            let _ = stopped.await;
            Ok(())
        }));
        Self {
            app,
            telegram,
            address,
            http: reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap(),
            dir,
            server,
            stop: Some(stop),
            task: Some(task),
        }
    }

    pub async fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(task) = self.task.take() {
            tokio::time::timeout(Duration::from_secs(40), task).await.expect("stops in time").unwrap().unwrap();
        }
    }

    /// Stops the bot and starts a new one with the same data.
    pub async fn restart(mut self, script: &str) -> Self {
        self.stop().await;
        write_ytdlp(self.dir.path(), script);
        Self::launch(self.telegram.clone(), self.server.clone(), self.dir.clone()).await
    }

    pub async fn change(&self, change: impl FnOnce(&mut Settings)) {
        let mut settings = (*self.app.settings.get()).clone();
        change(&mut settings);
        self.app.settings.save(settings).await.unwrap();
    }

    pub async fn without_gate(&self) {
        self.change(|settings| settings.gate_enabled = false).await;
    }

    pub fn data(&self, path: &str) -> PathBuf {
        self.dir.path().join("data").join(path)
    }

    pub fn state(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    pub async fn get(&self, url: &str) -> reqwest::Response {
        self.http.get(url).send().await.unwrap()
    }
}

fn write_ytdlp(dir: &Path, script: &str) {
    let clip = LazyLock::force(&CLIP);
    let text = format!(
        r#"#!/bin/sh
if [ "$2" = --version ]; then echo 2026.01.01; exit 0; fi
CLIP='{clip}'; PICTURE='{picture}'; STATE='{state}'
ALL="$*"
for LINK; do :; done
while [ $# -gt 0 ]; do [ "$1" = --output ] && OUT=$(dirname "$2"); shift; done
report() {{ echo "IGSAVE-FILE {{\"filepath\": \"$1\", \"title\": \"$2\", \"uploader\": \"Someone\"}}"; }}
echo "$LINK" >> "$STATE/started"
{script}
"#,
        clip = clip.display(),
        picture = clip.with_file_name("picture.jpg").display(),
        state = dir.display(),
    );
    let path = dir.join("yt-dlp");
    // Written elsewhere first: a running script must not change under its feet.
    let fresh = dir.join("yt-dlp.new");
    std::fs::write(&fresh, text).unwrap();
    std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::rename(&fresh, &path).unwrap();
}

/// Waits until `check` is true.
pub async fn eventually(what: &str, mut check: impl AsyncFnMut() -> bool) {
    for _ in 0..400 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("this never happened: {what}");
}
