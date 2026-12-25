//! What people experience in the chat.

use std::time::Duration;

use igsave::store::JobState;
use serde_json::Value;

use crate::setup::{Bot, CHANNEL, INVITE, eventually};
use crate::telegram::{BOT, local_path};

const ONE_VIDEO: &str = r#"echo 'IGSAVE-PROGRESS 40.0%|4|10|5|1'
cp "$CLIP" "$OUT/001-abc.mp4"; report "$OUT/001-abc.mp4" 'A nice: clip'"#;
const LINK: &str = "https://x.com/someone/status/1";
const USER: i64 = 42;

fn button(message: &Value, row: usize) -> (String, String) {
    let button = &message["reply_markup"]["inline_keyboard"][row][0];
    let text = |key: &str| button[key].as_str().unwrap_or_default().to_owned();
    (text("text"), if button["url"].is_null() { text("callback_data") } else { text("url") })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_arrives_with_a_working_direct_link() {
    let bot = Bot::start(ONE_VIDEO).await;
    bot.without_gate().await;
    bot.telegram.says(USER, 1, &format!("please {LINK}, thanks"));
    let video = bot.telegram.wait_for("sendVideo", |body| body["chat_id"] == USER).await;

    // The file goes by path, with everything an app needs to show it well.
    let path = local_path(video["video"].as_str().unwrap()).unwrap();
    assert_eq!(path.file_name().unwrap(), "001-abc.mp4");
    assert_eq!(
        (video["width"].as_i64(), video["height"].as_i64(), video["duration"].as_i64()),
        (Some(640), Some(360), Some(2))
    );
    assert_eq!(video["supports_streaming"], true);
    assert_eq!(video["caption"], format!("📥 via @{BOT}\n🔗 {LINK}"));
    let thumbnail = local_path(video["thumbnail"].as_str().unwrap()).unwrap();
    assert_eq!(std::fs::read(&thumbnail).unwrap()[..2], [0xff, 0xd8], "a JPEG");

    // The status message comes first and disappears at the end.
    let deleted = bot.telegram.wait_for("deleteMessage", |body| body["chat_id"] == USER).await;
    assert_eq!(bot.telegram.messages(USER), ["🚦 In queue..."]);
    assert_eq!(deleted["message_id"], 5001);

    let (label, url) = button(&video, 0);
    assert_eq!(label, "⬇️ Direct link (2 hours)");
    assert!(url.starts_with(&format!("{}/d/", bot.address)), "{url}");
    assert!(url.ends_with("/A%20nice%20clip.mp4"), "{url}");
    let token = url.split('/').nth(4).unwrap();
    assert!(token.len() >= 22, "at least 128 random bits");

    let file = std::fs::read(&path).unwrap();
    let whole = bot.get(&url).await;
    assert_eq!(whole.status(), 200);
    let header = |response: &reqwest::Response, name: &str| response.headers()[name].to_str().unwrap().to_owned();
    assert_eq!(header(&whole, "content-type"), "video/mp4");
    assert_eq!(header(&whole, "accept-ranges"), "bytes");
    assert_eq!(header(&whole, "x-content-type-options"), "nosniff");
    assert!(header(&whole, "x-robots-tag").contains("noindex"));
    assert!(header(&whole, "content-disposition").starts_with("attachment; filename=\"A nice clip.mp4\""));
    let tag = header(&whole, "etag");
    assert_eq!(whole.bytes().await.unwrap(), file);

    // Resuming: the second half, only if the file is still the same.
    let half = file.len() / 2;
    let rest =
        bot.http.get(&url).header("range", format!("bytes={half}-")).header("if-range", &tag).send().await.unwrap();
    assert_eq!(rest.status(), 206);
    assert_eq!(header(&rest, "content-range"), format!("bytes {half}-{}/{}", file.len() - 1, file.len()));
    assert_eq!(rest.bytes().await.unwrap(), file[half..]);
    let changed = bot.http.get(&url).header("range", "bytes=5-").header("if-range", "\"other\"").send().await.unwrap();
    assert_eq!(changed.status(), 200);
    let outside = bot.http.get(&url).header("range", format!("bytes={}-", file.len())).send().await.unwrap();
    assert_eq!(outside.status(), 416);
    let head = bot.http.head(&url).send().await.unwrap();
    assert_eq!((head.status().as_u16(), header(&head, "content-length")), (200, file.len().to_string()));

    // Without the name, and with a wrong token.
    let short = bot.get(&format!("{}/d/{token}", bot.address)).await;
    assert_eq!((short.status().as_u16(), header(&short, "location")), (307, url.clone()));
    let wrong = bot.get(&format!("{}/d/{}x/a.mp4", bot.address, token)).await;
    assert_eq!(wrong.status(), 404);
    assert!(wrong.text().await.unwrap().contains(&format!("https://t.me/{BOT}")));
    assert_eq!(bot.get(&format!("{}/d/", bot.address)).await.status(), 404);

    // Three downloads started at the first byte: whole, changed file, and the
    // dashboard sees them.
    eventually("downloads are counted", async || {
        let link = bot.app.db.link(token.to_owned()).await.unwrap().unwrap();
        link.hits == 2 && link.sent_bytes >= i64::try_from(file.len() * 2).unwrap()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn links_expire_and_files_are_deleted() {
    let bot = Bot::start(ONE_VIDEO).await;
    bot.without_gate().await;
    bot.telegram.says(USER, 1, LINK);
    let (_, url) = button(&bot.telegram.wait_for("sendVideo", |_| true).await, 0);
    bot.telegram.wait_for("deleteMessage", |_| true).await;
    let job = bot.app.db.job(1).await.unwrap().unwrap();
    let dir = bot.app.cache.dir(&job.file_key);

    // The same link again comes from disk and extends the files' life.
    bot.telegram.says(USER, 2, LINK);
    eventually("the second request is done", async || {
        bot.app.db.job(2).await.unwrap().is_some_and(|job| job.state == JobState::Done && job.from_disk)
    })
    .await;
    let started = std::fs::read_to_string(bot.state("started")).unwrap();
    assert_eq!(started.lines().count(), 1, "downloaded only once");

    let now = igsave::util::now();
    bot.app.db.restart_links(1, now - 7200, now).await.unwrap();
    let expired = bot.get(&url).await;
    assert_eq!(expired.status(), 410);
    let page = expired.text().await.unwrap();
    assert!(page.contains("This link has expired") && page.contains("work for 2 hours"), "{page}");

    bot.app.cache.sweep(now).await.unwrap();
    assert!(dir.exists(), "the second link still needs the files");
    bot.app.cache.sweep(now + 7300).await.unwrap();
    assert!(!dir.exists(), "all links have ended");
    let second = bot.app.db.job_links(2).await.unwrap().remove(0);
    let gone = bot.get(&bot.app.links.address_of(&second)).await;
    assert_eq!(gone.status(), 410);
    assert!(gone.text().await.unwrap().contains("This file is gone"));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_channel_members_get_in() {
    let bot = Bot::start(ONE_VIDEO).await;
    bot.telegram.says(USER, 1, "/start");
    let hello = bot.telegram.wait_for("sendMessage", |body| body["reply_parameters"]["message_id"] == 1).await;
    assert_eq!(
        hello["text"],
        "👋 Send an Instagram, X (Twitter), TikTok, YouTube, Facebook, Pinterest, SoundCloud, Spotify, or Reddit link to download it. You need to be a member of our channel to use this bot."
    );
    assert_eq!(button(&hello, 0), ("📢 Join Channel".into(), INVITE.into()));
    assert_eq!(button(&hello, 1), ("✅ I joined the channel".into(), "check_join".into()));

    bot.telegram.says(USER, 2, LINK);
    bot.telegram.wait_for_text(USER, "🔒 You need to join our channel to use this bot.").await;
    // The reminder comes at most once a minute.
    bot.telegram.says(USER, 3, "https://x.com/someone/status/2");
    bot.telegram.presses(USER, "check_join");
    let answer = bot.telegram.wait_for("answerCallbackQuery", |_| true).await;
    assert_eq!(
        (answer["text"].as_str().unwrap(), answer["show_alert"].as_bool()),
        ("❌ You haven't joined the channel yet.", Some(true))
    );
    let reminders = bot.telegram.messages(USER).iter().filter(|text| text.starts_with('🔒')).count();
    assert_eq!(reminders, 1);
    assert_eq!(bot.telegram.calls("getChatMember").len(), 1, "asked once, then remembered");

    // Changes in other channels mean nothing.
    bot.telegram.member_changes(CHANNEL - 1, USER, "member", igsave::util::now() + 10);
    bot.telegram.member_changes(CHANNEL, USER, "member", igsave::util::now() + 20);
    eventually("the join is recorded", async || {
        bot.app.db.member_status(USER).await.unwrap().as_deref() == Some("member")
    })
    .await;
    bot.telegram.presses(USER, "check_join");
    bot.telegram.wait_for("answerCallbackQuery", |body| body["text"] == "✅ Joined!").await;
    let video = bot.telegram.wait_for("sendVideo", |_| true).await;
    assert!(video["caption"].as_str().unwrap().ends_with("/status/2"), "the latest request wins");

    bot.telegram.presses(USER, "check_join");
    bot.telegram
        .wait_for("answerCallbackQuery", |body| body["text"] == "✅ You're in! Send a link to get started.")
        .await;
    bot.telegram.presses(USER, "q:1");
    bot.telegram
        .wait_for("answerCallbackQuery", |body| body["text"] == "⌛ That request expired, send the link again.")
        .await;

    // Leaving takes effect at once.
    bot.telegram.member_changes(CHANNEL, USER, "left", igsave::util::now() + 30);
    eventually("the exit is recorded", async || {
        bot.app.db.member_status(USER).await.unwrap().as_deref() == Some("left")
    })
    .await;
    bot.telegram.says(USER, 9, "https://x.com/someone/status/3");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(bot.telegram.calls("sendVideo").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn albums_are_followed_by_their_links() {
    let script = r#"for N in 1 2 3; do cp "$PICTURE" "$OUT/00$N-p$N.jpg"; report "$OUT/00$N-p$N.jpg" 'Holiday'; done
cp "$CLIP" "$OUT/004-v.mp4"; report "$OUT/004-v.mp4" 'Holiday'"#;
    let bot = Bot::start(script).await;
    bot.without_gate().await;
    bot.telegram.says(USER, 1, LINK);
    let album = bot.telegram.wait_for("sendMediaGroup", |_| true).await;
    let media = album["media"].as_array().unwrap();
    let kinds: Vec<_> = media.iter().map(|item| item["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["photo", "photo", "photo", "video"]);
    assert_eq!(media[0]["caption"], format!("📥 via @{BOT}\n🔗 {LINK}"));
    assert!(media[1]["caption"].is_null());
    assert_eq!(media[3]["width"], 640);
    assert!(local_path(media[3]["thumbnail"].as_str().unwrap()).is_some());

    let links = bot.telegram.wait_for("sendMessage", |body| body["text"].as_str().unwrap().starts_with('⬇')).await;
    assert_eq!(links["text"], "⬇️ Direct links for this post. They work for 2 hours.");
    assert_eq!(links["reply_markup"]["inline_keyboard"].as_array().unwrap().len(), 4);
    let (label, url) = button(&links, 1);
    assert_eq!(label, "⬇️ 2. Holiday (2).jpg");
    let picture = bot.get(&url).await;
    assert_eq!((picture.status().as_u16(), picture.headers()["content-type"].to_str().unwrap()), (200, "image/jpeg"));
}

#[tokio::test(flavor = "multi_thread")]
async fn files_too_big_for_telegram_come_as_a_link() {
    let bot = Bot::start(r#"truncate -s 3M "$OUT/001-big.bin"; report "$OUT/001-big.bin" 'Big one'"#).await;
    bot.change(|settings| {
        settings.gate_enabled = false;
        settings.telegram_max_mb = 2;
    })
    .await;
    bot.telegram.says(USER, 1, LINK);
    let message = bot.telegram.wait_for("sendMessage", |body| body["text"].as_str().unwrap().starts_with('📦')).await;
    assert!(message["text"].as_str().unwrap().contains("This file is 3 MB, and Telegram only takes up to 2 MB."));
    let (label, url) = button(&message, 0);
    assert_eq!(label, "⬇️ Direct link (2 hours)");
    assert_eq!(bot.http.head(&url).send().await.unwrap().status(), 200);
    assert!(bot.telegram.calls("sendVideo").is_empty());

    // Beyond the overall limit there is nothing at all.
    bot.change(|settings| settings.max_file_mb = 1).await;
    bot.telegram.says(USER, 2, "https://x.com/someone/status/2");
    bot.telegram
        .wait_for("editMessageText", |body| body["text"] == "❌ This file is larger than the 1 MB limit.")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_and_running_jobs_survive_a_restart() {
    let bot = Bot::start("sleep 60").await;
    bot.change(|settings| {
        settings.gate_enabled = false;
        settings.workers = 1;
    })
    .await;
    bot.telegram.says(USER, 1, LINK);
    bot.telegram.says(USER, 2, "https://x.com/someone/status/2");
    eventually("one runs, one waits", async || {
        let states: Vec<_> = bot.app.db.open_jobs().await.unwrap().iter().map(|job| job.state).collect();
        states == [JobState::Running, JobState::Queued]
    })
    .await;

    let mut bot = bot.restart(ONE_VIDEO).await;
    for number in [1, 2] {
        let video = bot
            .telegram
            .wait_for("sendVideo", |body| body["caption"].as_str().unwrap().ends_with(&format!("/status/{number}")))
            .await;
        assert_eq!(video["chat_id"], USER);
    }
    // The user keeps the same two status messages.
    assert_eq!(bot.telegram.messages(USER), ["🚦 In queue...", "🚦 In queue..."]);
    bot.telegram.wait_for("deleteMessage", |body| body["message_id"] == 5002).await;
    bot.stop().await;
    assert!(std::fs::read_dir(bot.data("work")).unwrap().next().is_none(), "scratch space is empty");
}

/// Cutting off an upload would mean sending the file a second time later.
#[tokio::test(flavor = "multi_thread")]
async fn stopping_waits_for_an_upload() {
    let mut bot = Bot::start(ONE_VIDEO).await;
    bot.without_gate().await;
    bot.telegram.set_upload_time(Duration::from_secs(3));
    bot.telegram.says(USER, 1, LINK);
    bot.telegram.wait_for("sendVideo", |_| true).await;
    bot.stop().await;
    assert_eq!(bot.app.db.job(1).await.unwrap().unwrap().state, JobState::Done);
    let bot = bot.restart(ONE_VIDEO).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(bot.telegram.calls("sendVideo").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn trouble_with_telegram() {
    let bot = Bot::start(ONE_VIDEO).await;
    bot.without_gate().await;
    // Flood control: wait and send again.
    bot.telegram.fail_next("sendVideo", 429, "Too Many Requests: retry after 1", Some(1));
    bot.telegram.says(USER, 1, LINK);
    eventually("sent at the second try", async || bot.telegram.calls("sendVideo").len() == 2).await;

    // A refusal: the user still gets the direct link.
    bot.telegram.fail_next("sendVideo", 400, "Bad Request: VIDEO_FILE_INVALID", None);
    bot.telegram.says(USER, 2, LINK);
    let message = bot.telegram.wait_for("sendMessage", |body| body["text"].as_str().unwrap().starts_with('⚠')).await;
    assert_eq!(
        message["text"],
        "⚠️ Telegram didn't accept this one. Download it with the direct link instead. It works for 2 hours."
    );
    assert_eq!(bot.get(&button(&message, 0).1).await.status(), 200);
    eventually("noted in the history", async || {
        bot.app
            .db
            .job(2)
            .await
            .unwrap()
            .is_some_and(|job| job.state == JobState::Done && job.error_kind.as_deref() == Some("telegram"))
    })
    .await;

    // The user blocked the bot.
    bot.telegram.fail_next("sendVideo", 403, "Forbidden: bot was blocked by the user", None);
    bot.telegram.says(USER, 3, LINK);
    eventually("remembered as unreachable", async || {
        bot.app.db.job(3).await.unwrap().is_some_and(|job| job.error_kind.as_deref() == Some("person"))
            && bot.app.db.user(USER).await.unwrap().unwrap().unreachable
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn limits_and_refusals() {
    let bot = Bot::start("echo 'ERROR: [x] 1: This post is private' >&2; exit 1").await;
    bot.change(|settings| {
        settings.gate_enabled = false;
        settings.rate_limit_count = 1;
        settings.disabled_sites = vec!["tiktok".into()];
    })
    .await;
    bot.telegram.says(USER, 1, "https://example.com/video");
    bot.telegram.wait_for_text(USER, "🚫 That link isn't supported.").await;
    bot.telegram.says(USER, 2, "https://www.tiktok.com/@a/video/1");
    bot.telegram.wait_for_text(USER, "🚫 Downloads from TikTok are switched off right now.").await;

    bot.telegram.says(USER, 3, LINK);
    bot.telegram
        .wait_for("editMessageText", |body| {
            body["text"] == "❌ Couldn't download that — post may be private, removed, or too large."
        })
        .await;
    let job = bot.app.db.job(1).await.unwrap().unwrap();
    assert_eq!((job.state, job.error_kind.as_deref()), (JobState::Failed, Some("login")));
    assert_eq!(job.error_detail.as_deref(), Some("ERROR: [x] 1: This post is private"));
    assert!(!bot.app.cache.dir(&job.file_key).exists(), "nothing is left behind");

    bot.telegram.says(USER, 4, LINK);
    bot.telegram.wait_for_text(USER, "⏳ Too many requests, slow down.").await;

    bot.app.db.set_ban(USER, Some((1, String::new()))).await.unwrap();
    bot.telegram.says(USER, 5, LINK);
    bot.telegram.wait_for_text(USER, "🚫 You can't use this bot.").await;
    bot.telegram.says(USER, 6, "just chatting");

    // A full disk stops new downloads, and says so.
    bot.change(|settings| {
        settings.min_free_mb = u32::MAX;
        settings.rate_limit_count = 100;
    })
    .await;
    bot.telegram.says(USER + 1, 7, "https://x.com/someone/status/9");
    bot.telegram
        .wait_for("editMessageText", |body| {
            body["text"] == "💾 The server is low on disk space right now. Please try again later."
        })
        .await;
    assert_eq!(std::fs::read_to_string(bot.state("started")).unwrap().lines().count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn hanging_and_cancelled_downloads_end() {
    // The helper ignores polite requests and keeps the output open.
    let bot = Bot::start(r#"(trap '' TERM; sleep 300; touch "$STATE/survived") & sleep 300"#).await;
    bot.change(|settings| {
        settings.gate_enabled = false;
        settings.job_timeout_minutes = 0;
    })
    .await;
    bot.telegram.says(USER, 1, LINK);
    bot.telegram
        .wait_for("editMessageText", |body| {
            body["text"].as_str().unwrap().starts_with("⏱️ This download took too long")
        })
        .await;

    bot.change(|settings| settings.job_timeout_minutes = 60).await;
    bot.telegram.says(USER, 2, LINK);
    eventually("the second one runs", async || {
        bot.app.db.job(2).await.unwrap().is_some_and(|job| job.state == JobState::Running)
    })
    .await;
    assert!(igsave::engine::Engine::cancel(&bot.app, 2).await.unwrap());
    bot.telegram.wait_for("editMessageText", |body| body["text"] == "🛑 This download was cancelled.").await;
    let processes =
        std::process::Command::new("pgrep").args(["-f", bot.state("yt-dlp").to_str().unwrap()]).output().unwrap();
    assert!(processes.stdout.is_empty(), "helpers are still running: {}", String::from_utf8_lossy(&processes.stdout));
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_never_repeats_itself() {
    let script = format!("echo 'IGSAVE-PROGRESS 55.0%|4|10|5|1'; sleep 12\n{ONE_VIDEO}");
    let bot = Bot::start(&script).await;
    bot.without_gate().await;
    bot.telegram.says(USER, 1, LINK);
    bot.telegram.wait_for("sendVideo", |_| true).await;
    let texts: Vec<_> =
        bot.telegram.calls("editMessageText").iter().map(|body| body["text"].as_str().unwrap().to_owned()).collect();
    assert_eq!(texts, ["⬇️ Downloading 55%"], "one change, one edit");
}
