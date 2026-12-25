//! Downloads through the yt-dlp program.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use super::{ErrorKind, FetchError, Fetched, Request, Transfer};
use crate::exit;
use crate::media::MediaKind;
use crate::process::{self, Args};
use crate::util::tail;

/// Marks our own lines in yt-dlp's output.
const FILE: &str = "IGSAVE-FILE ";
const PROGRESS: &str = "IGSAVE-PROGRESS ";
const SELECTED: &str = "IGSAVE-SELECTED";
const LIST: &str = "IGSAVE-LIST ";

/// In front of words to search for on YouTube; yields the first result.
pub const SEARCH: &str = "ytsearch1:";

/// YouTube sometimes answers a perfectly good request with 403, or asks for
/// proof that nobody is a bot. Simply asking again often helps.
const ATTEMPTS: usize = 3;
/// With a proxy that changes its address after every refusal, more tries make
/// sense: sites accept perhaps every second or third address.
const ATTEMPTS_WITH_NEW_EXITS: usize = 7;
/// Before asking again after the question about bots.
const PAUSE: Duration = if cfg!(test) { Duration::ZERO } else { Duration::from_secs(4) };

/// Versions of a video to try until one fits into a Telegram upload.
const FITTING_ATTEMPTS: usize = 12;

/// Downloads `address`, which may differ from the link the user sent.
pub async fn fetch(request: &Request, address: &str, extra: &[String]) -> Result<Vec<Fetched>, FetchError> {
    let proxy = request.proxy_renew_url.as_deref();
    let attempts = if proxy.is_some() { ATTEMPTS_WITH_NEW_EXITS } else { ATTEMPTS };
    let mut last = Failure::default();
    for attempt in 1..=attempts {
        let used = match proxy {
            Some(proxy) => exit::current(proxy).await,
            None => None,
        };
        match run(request, address, extra, request.size_limit).await {
            Ok(files) => return Ok(files),
            Err(failure) => last = failure,
        }
        let doubted = last.output.contains("not a bot");
        if attempt == attempts || !(doubted || last.output.contains("HTTP Error 403")) {
            break;
        }
        if let Some(proxy) = proxy {
            if !exit::replace(proxy, used.as_deref()).await {
                break;
            }
        } else if doubted {
            tokio::time::sleep(PAUSE).await;
        }
    }
    Err(last.into_error(request.size_limit))
}

/// Like [`fetch`], for modules that know the title better than yt-dlp does from
/// a bare file address.
pub async fn fetch_titled(
    request: &Request,
    address: &str,
    extra: &[String],
    title: Option<String>,
) -> Result<Vec<Fetched>, FetchError> {
    let mut files = fetch(request, address, extra).await?;
    if title.is_some() {
        for file in &mut files {
            file.title.clone_from(&title);
        }
    }
    Ok(files)
}

/// Pornhub offers the same video in several complete versions. This takes the
/// best one that still fits into a Telegram upload. Sizes are often only
/// estimates, so a version can turn out too big and the next one gets its turn.
/// If nothing fits, the best version is downloaded and sent as a link.
pub async fn fetch_fitting(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    let limit = request.telegram_limit.min(request.size_limit);
    for rank in 1..=FITTING_ATTEMPTS {
        let extra = [
            "--compat-options".to_owned(),
            "manifest-filesize-approx".to_owned(),
            "-S".to_owned(),
            "res".to_owned(),
            "-f".to_owned(),
            format!("b.{rank}[filesize<=?{limit}][filesize_approx<=?{limit}]"),
            "--print".to_owned(),
            format!("before_dl:{SELECTED}"),
        ];
        match run(request, &request.url, &extra, limit).await {
            Ok(files) => {
                if sizes_within(&files, limit).await {
                    return Ok(files);
                }
                for file in &files {
                    let _ = tokio::fs::remove_file(&file.path).await;
                }
            }
            // yt-dlp noticed by itself that this version is too big.
            Err(failure) if failure.skipped => {}
            Err(failure) if failure.output.contains("Requested format is not available") => break,
            Err(failure) if failure.output.contains("HTTP Error 403") => {}
            Err(failure) => return Err(failure.into_error(limit)),
        }
    }
    fetch(request, &request.url, &[]).await
}

/// For sites with picture posts. There, "no video" means "it's a picture". On a
/// video site it means that yt-dlp couldn't read the page, and a preview picture
/// in place of the video would be wrong.
pub async fn fetch_or_pictures(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    match fetch(request, &request.url, &[]).await {
        Err(error)
            if error.detail.contains("No video formats found") || error.detail.contains("no video in this post") =>
        {
            fetch_pictures(request).await
        }
        other => other,
    }
}

/// Pictures aren't "videos" to yt-dlp, but it can save them as thumbnails. It
/// reports an error even when that works, so what counts is what ended up in the
/// directory.
async fn fetch_pictures(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    let extra = ["--write-thumbnail", "--skip-download", "--ignore-no-formats-error"].map(str::to_owned);
    let failure = run(request, &request.url, &extra, request.size_limit).await.err().unwrap_or_default();
    let mut pictures = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(&request.dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            if MediaKind::of(&entry.path()) == MediaKind::Photo {
                pictures.push(Fetched::at(entry.path()));
            }
        }
    }
    if pictures.is_empty() {
        return Err(failure.into_error(request.size_limit));
    }
    pictures.sort_by(|one, other| one.path.cmp(&other.path));
    Ok(pictures)
}

async fn sizes_within(files: &[Fetched], limit: u64) -> bool {
    for file in files {
        match tokio::fs::metadata(&file.path).await {
            Ok(info) if info.len() <= limit => {}
            _ => return false,
        }
    }
    true
}

#[derive(Debug, Default)]
pub struct Failure {
    pub output: String,
    /// yt-dlp picked a version and then left it out without an error.
    skipped: bool,
    silent: bool,
    /// The link leads to a playlist, a profile or something like that.
    list: bool,
}

impl Failure {
    fn into_error(self, limit: u64) -> FetchError {
        if self.list {
            return FetchError::new(ErrorKind::List, "the link leads to a whole list, not to a single post");
        }
        if self.skipped || self.silent {
            let limit = crate::util::human_bytes(limit);
            return FetchError::new(ErrorKind::TooLarge, format!("the file is larger than {limit}"));
        }
        let reason = self
            .output
            .lines()
            .rev()
            .find(|line| line.contains("ERROR"))
            .unwrap_or_else(|| tail(self.output.trim(), 500));
        let reason = match reason.trim() {
            "" => "yt-dlp failed without saying why",
            reason => reason,
        };
        FetchError::from_text(crate::util::shorten(reason, 700))
    }
}

/// Nobody who sends the link of a playlist or a profile wants hundreds of files.
/// yt-dlp doesn't even start on those, and [`is_list`] notices why.
fn one_post_only(args: &mut Args, items: u32) {
    args.add("--no-playlist").add("--playlist-items").add(format!("1:{items}"));
    let allowed = if items == 1 {
        // On pages it doesn't know, yt-dlp calls everything it finds a playlist;
        // there the first video is the right one.
        vec!["!playlist_id".to_owned(), "playlist_count=1".to_owned(), "extractor_key=Generic".to_owned()]
    } else {
        vec![format!("playlist_count<=?{items}")]
    };
    for rule in allowed {
        args.add("--match-filters").add(rule);
    }
    args.add("--print").add(format!("playlist:{LIST}%(extractor_key)s %(playlist_count)s"));
}

fn is_list(output: &str, items: u32) -> bool {
    output.lines().filter_map(|line| line.strip_prefix(LIST)?.split_once(' ')).any(|(finder, count)| {
        finder != "Generic"
            && match count.trim().parse::<u32>() {
                Ok(count) => count > items,
                // Profiles don't say how long they are. Albums always do.
                Err(_) => items == 1,
            }
    })
}

fn base_args(request: &Request, limit: u64) -> Args {
    let mut args = Args::new();
    args.add("--ignore-config").add("--no-warnings").add("--color").add("never");
    args.add("--cache-dir").add(&request.ytdlp_cache);
    // Plain ASCII names on disk; the readable name is kept separately.
    args.add("--restrict-filenames");
    args.add("--output").add(request.dir.join("%(autonumber)03d-%(id).60B.%(ext)s"));
    args.add("--print").add(format!("after_move:{FILE}%(.{{filepath,title,artist,uploader,width,height,duration}})j"));
    args.add("--merge-output-format").add("mp4");
    args.add("--concurrent-fragments").add("4");
    // Without this, yt-dlp skips broken pieces and hands back a video with holes.
    args.add("--abort-on-unavailable-fragments");
    args.add("--socket-timeout").add("30");
    // Several sites only answer clients that look like a real browser.
    args.add("--extractor-args").add("generic:impersonate");
    args.add("--max-filesize").add(limit.to_string());
    args.add("--progress").add("--newline").add("--progress-template").add(format!(
        "download:{PROGRESS}%(progress._percent_str)s|%(progress.downloaded_bytes)s|\
         %(progress.total_bytes,progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s"
    ));
    if let Some(cookies) = &request.cookies {
        args.add("--cookies").add(cookies);
    }
    if let Some(proxy) = &request.proxy {
        args.add("--proxy").add(proxy);
    }
    // The program unpacks itself on every start. Keeping that inside the job's
    // scratch space means nothing is left behind if it gets killed.
    args.env("TMPDIR", &request.work_dir);
    args
}

async fn run(request: &Request, address: &str, extra: &[String], limit: u64) -> Result<Vec<Fetched>, Failure> {
    let mut args = base_args(request, limit);
    // Our own searches for a song are lists too, with exactly one result.
    if !address.starts_with(SEARCH) {
        one_post_only(&mut args, request.items);
    }
    args.extend(extra).add("--").add(address);
    let progress = request.progress.clone();
    let output = process::run(&request.ytdlp, args, move |line| {
        if let Some(transfer) = parse_progress(line) {
            progress(transfer);
        }
    })
    .await
    .map_err(|error| Failure { output: error.to_string(), ..Failure::default() })?;

    let files = parse_files(&output.stdout, &request.dir);
    // Trust a file that's really there over an exit code: yt-dlp can stumble
    // over harmless clean-up after the download itself went fine.
    if !files.is_empty() && files.iter().all(|file| file.path.is_file()) {
        return Ok(files);
    }
    Err(Failure {
        skipped: output.success && output.stdout.lines().any(|line| line == SELECTED),
        silent: output.success,
        list: is_list(&output.stdout, request.items),
        output: output.stderr,
    })
}

fn parse_progress(line: &str) -> Option<Transfer> {
    let mut parts = line.strip_prefix(PROGRESS)?.split('|').map(str::trim);
    let percent = parts.next()?.trim_end_matches('%').parse::<f64>().ok()?;
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped, and fractions don't matter")]
    let mut number = || {
        parts
            .next()
            .and_then(|text| text.parse::<f64>().ok())
            .filter(|number| number.is_finite() && *number >= 0.0)
            .map(|number| number as u64)
    };
    let (done, total, speed, eta) = (number(), number(), number(), number());
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 0-100")]
    let percent = percent.clamp(0.0, 100.0) as u8;
    Some(Transfer { percent, done, total, speed, eta })
}

fn parse_files(output: &str, dir: &Path) -> Vec<Fetched> {
    #[derive(Deserialize)]
    struct File {
        filepath: PathBuf,
        title: Option<String>,
        artist: Option<String>,
        uploader: Option<String>,
        width: Option<f64>,
        height: Option<f64>,
        duration: Option<f64>,
    }
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "sizes and seconds")]
    let whole =
        |number: Option<f64>| number.filter(|number| *number >= 1.0 && *number < 1e9).map(|number| number as u32);
    output
        .lines()
        .filter_map(|line| line.strip_prefix(FILE))
        .filter_map(|json| serde_json::from_str::<File>(json).ok())
        // Only ever touch what was put into this download's own directory.
        .filter(|file| file.filepath.parent() == Some(dir))
        .map(|file| Fetched {
            title: file.title.filter(|title| !title.trim().is_empty()),
            performer: file.artist.or(file.uploader).filter(|name| !name.trim().is_empty()),
            caption: None,
            width: whole(file.width),
            height: whole(file.height),
            duration: whole(file.duration),
            path: file.filepath,
        })
        .collect()
}

#[cfg(test)]
pub mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::platform::WebClient;

    /// A request that runs `script` in place of yt-dlp.
    #[cfg(unix)]
    pub fn request_with(dir: &Path, script: &str) -> Request {
        use std::os::unix::fs::PermissionsExt;
        let program = dir.join("yt-dlp");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut request = request(dir);
        request.ytdlp = program;
        request
    }

    pub fn request(dir: &Path) -> Request {
        let files = dir.join("files");
        std::fs::create_dir_all(&files).unwrap();
        Request {
            url: "https://example.org/clip".into(),
            quality: String::new(),
            dir: files,
            work_dir: dir.to_owned(),
            ytdlp: PathBuf::from("yt-dlp"),
            ytdlp_cache: dir.join("cache"),
            web: WebClient::new(None).unwrap(),
            cookies: None,
            proxy: None,
            proxy_renew_url: None,
            items: 1,
            telegram_limit: 1 << 20,
            size_limit: 10 << 20,
            progress: Arc::new(|_| {}),
        }
    }

    #[test]
    fn reads_progress_lines() {
        let transfer = parse_progress("IGSAVE-PROGRESS  20.5%|1000|5000.0|250.7|16").unwrap();
        assert_eq!(
            transfer,
            Transfer { percent: 20, done: Some(1000), total: Some(5000), speed: Some(250), eta: Some(16) }
        );
        let unknown = parse_progress("IGSAVE-PROGRESS 100.0%|NA|NA|NA|NA").unwrap();
        assert_eq!(unknown, Transfer { percent: 100, ..Transfer::default() });
        assert_eq!(parse_progress("/tmp/video.mp4"), None);
        assert_eq!(parse_progress("IGSAVE-PROGRESS N/A|1|1|1|1"), None);
    }

    #[test]
    fn reads_file_lines_from_the_right_directory_only() {
        let output = concat!(
            "[download] something\n",
            "IGSAVE-FILE {\"filepath\": \"/d/001-a.mp4\", \"title\": \"T\", \"uploader\": \"U\", \"width\": 640, \"height\": 360, \"duration\": 7.8}\n",
            "IGSAVE-FILE {\"filepath\": \"/etc/passwd\"}\n",
            "IGSAVE-FILE broken\n",
        );
        let files = parse_files(output, Path::new("/d"));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].title.as_deref(), Some("T"));
        assert_eq!(files[0].performer.as_deref(), Some("U"));
        assert_eq!((files[0].width, files[0].height, files[0].duration), (Some(640), Some(360), Some(7)));
    }

    #[test]
    fn arguments_never_mix_with_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let mut request = request(dir.path());
        request.cookies = Some("/c/x.txt".into());
        request.proxy = Some("socks5h://127.0.0.1:1".into());
        let mut args = base_args(&request, 99);
        args.add("--").add("--exec=evil");
        let texts = args.texts();
        assert_eq!(texts[texts.len() - 2..], ["--", "--exec=evil"]);
        for pair in [["--max-filesize", "99"], ["--cookies", "/c/x.txt"], ["--proxy", "socks5h://127.0.0.1:1"]] {
            assert!(texts.windows(2).any(|window| window == pair), "{pair:?}");
        }
        assert!(texts.contains(&"--abort-on-unavailable-fragments".to_owned()));
    }

    #[test]
    fn whole_lists_are_noticed() {
        for (output, items, expected) in [
            ("IGSAVE-LIST YoutubeTab 19", 1, true),
            ("x\nIGSAVE-LIST TikTokUser NA\n", 1, true),
            ("IGSAVE-LIST YoutubeSearch 1", 1, false),
            ("IGSAVE-LIST Generic 4", 1, false),
            ("IGSAVE-LIST Instagram 12", 20, false),
            ("IGSAVE-LIST Instagram NA", 20, false),
            ("IGSAVE-LIST Reddit 21", 20, true),
            ("nothing", 1, false),
        ] {
            assert_eq!(is_list(output, items), expected, "{output}");
        }
    }

    /// Spotify's songs are found this way; the rule against lists must not apply.
    #[cfg(unix)]
    #[tokio::test]
    async fn searches_are_not_treated_as_lists() {
        let dir = tempfile::tempdir().unwrap();
        let script = format!(
            "{REPORT}\ncase \"$ALL\" in *--match-filters*) echo 'IGSAVE-LIST YoutubeSearch NA'; exit 0 ;; esac\n\
             echo data > $OUT/001-a.mp3\nreport $OUT/001-a.mp3"
        );
        let request = request_with(dir.path(), &script);
        assert!(fetch(&request, &format!("{SEARCH}some song"), &[]).await.is_ok());
        assert_eq!(fetch(&request, "https://example.org/list", &[]).await.unwrap_err().kind, ErrorKind::List);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_playlist_is_refused_with_its_own_reason() {
        let dir = tempfile::tempdir().unwrap();
        let request =
            request_with(dir.path(), "echo 'ERROR: [soundcloud] 1: DRM' >&2\necho 'IGSAVE-LIST SoundcloudSet 6'");
        let error = fetch(&request, "https://example.org/set", &[]).await.unwrap_err();
        assert_eq!(error.kind, ErrorKind::List);
    }

    #[cfg(unix)]
    const REPORT: &str = r#"report() { echo "IGSAVE-FILE {\"filepath\": \"$1\", \"title\": \"Clip\"}"; }
for last; do :; done
while [ $# -gt 0 ]; do [ "$1" = --output ] && OUT=$(dirname "$2"); ALL="$ALL $1"; shift; done"#;

    #[cfg(unix)]
    #[tokio::test]
    async fn downloads_and_reports_progress() {
        let dir = tempfile::tempdir().unwrap();
        let mut request = request_with(
            dir.path(),
            &format!(
                "{REPORT}\necho 'IGSAVE-PROGRESS 50.0%|1|2|3|4'\necho data > $OUT/001-a.mp4\nreport $OUT/001-a.mp4"
            ),
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        request.progress = Arc::new(move |transfer| log.lock().unwrap().push(transfer.percent));
        let files = fetch(&request, "https://example.org/clip", &[]).await.unwrap();
        assert_eq!(files[0].title.as_deref(), Some("Clip"));
        assert_eq!(*seen.lock().unwrap(), [50]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn retries_refusals_but_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let count = dir.path().join("count");
        let script = |error: &str| format!("echo x >> '{}'\necho 'ERROR: {error}' >&2\nexit 1", count.display());
        let request = request_with(dir.path(), &script("unable to download video data: HTTP Error 403: Forbidden"));
        let error = fetch(&request, "https://example.org/clip", &[]).await.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Blocked);
        assert_eq!(std::fs::read_to_string(&count).unwrap().lines().count(), 3);

        std::fs::remove_file(&count).unwrap();
        let request = request_with(dir.path(), &script("Sign in to confirm you’re not a bot."));
        let error = fetch(&request, "https://example.org/clip", &[]).await.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Blocked);
        assert_eq!(std::fs::read_to_string(&count).unwrap().lines().count(), 3);

        std::fs::remove_file(&count).unwrap();
        let request = request_with(dir.path(), &script("Video unavailable"));
        let error = fetch(&request, "https://example.org/clip", &[]).await.unwrap_err();
        assert_eq!(error.kind, ErrorKind::NotFound);
        assert_eq!(error.detail, "ERROR: Video unavailable");
        assert_eq!(std::fs::read_to_string(&count).unwrap().lines().count(), 1);
    }

    /// Works only through the third address the proxy offers.
    #[cfg(unix)]
    #[tokio::test]
    async fn changes_the_exit_until_the_file_comes() {
        use axum::routing::get;
        let dir = tempfile::tempdir().unwrap();
        let exits = dir.path().join("exit");
        std::fs::write(&exits, "1").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = format!("http://{}/", listener.local_addr().unwrap());
        let (now, next) = (exits.clone(), exits.clone());
        let answer = |number: u32| format!(r#"{{"accepted": true, "address": "{number}"}}"#);
        let read = |path: &Path| std::fs::read_to_string(path).unwrap().trim().parse::<u32>().unwrap();
        let app = axum::Router::new().route(
            "/",
            get(move || async move { answer(read(&now)) }).post(move |body: String| async move {
                let number = read(&next);
                assert_eq!(body, format!(r#"{{"address":"{number}"}}"#));
                std::fs::write(&next, (number + 1).to_string()).unwrap();
                answer(number + 1)
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let script = format!(
            "{REPORT}\ncase $(cat '{}') in 1) echo 'ERROR: not a bot' >&2; exit 1 ;; 2) echo 'ERROR: HTTP Error 403' >&2; \
             exit 1 ;; esac\necho data > $OUT/001-a.mp4\nreport $OUT/001-a.mp4",
            exits.display()
        );
        let mut request = request_with(dir.path(), &script);
        request.proxy_renew_url = Some(proxy);
        assert_eq!(fetch(&request, "https://example.org/clip", &[]).await.unwrap().len(), 1);
        assert_eq!(std::fs::read_to_string(&exits).unwrap(), "3");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_silent_skip_means_too_large() {
        let dir = tempfile::tempdir().unwrap();
        let request = request_with(dir.path(), "exit 0");
        let error = fetch(&request, "https://example.org/clip", &[]).await.unwrap_err();
        assert_eq!(error.kind, ErrorKind::TooLarge);
        assert!(error.detail.contains("10 MB"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn trusts_a_finished_file_over_the_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let request =
            request_with(dir.path(), &format!("{REPORT}\necho data > $OUT/001-a.mp4\nreport $OUT/001-a.mp4\nexit 1"));
        assert_eq!(fetch(&request, "https://example.org/clip", &[]).await.unwrap().len(), 1);
    }

    /// The first version is skipped by yt-dlp, the second turns out too big,
    /// the third is exactly at the limit.
    #[cfg(unix)]
    #[tokio::test]
    async fn pornhub_takes_the_best_version_that_fits() {
        let dir = tempfile::tempdir().unwrap();
        let script = format!(
            r#"{REPORT}
MOVIE=$OUT/001-clip.mkv
case "$ALL" in
  *"b.1["*) echo IGSAVE-SELECTED; exit 0 ;;
  *"b.2["*) truncate -s 1048577 $MOVIE ;;
  *"b.3["*) test ! -e $MOVIE && truncate -s 1048576 $MOVIE || exit 1 ;;
  *) exit 1 ;;
esac
report $MOVIE"#
        );
        let request = request_with(dir.path(), &script);
        let files = fetch_fitting(&request).await.unwrap();
        assert_eq!(std::fs::metadata(&files[0].path).unwrap().len(), 1 << 20);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pornhub_falls_back_to_the_best_version() {
        let dir = tempfile::tempdir().unwrap();
        let script = format!(
            r#"{REPORT}
case "$ALL" in
  *"b.1["*) echo 'ERROR: Requested format is not available' >&2; exit 1 ;;
  *"b."*) exit 9 ;;
esac
truncate -s 5000000 $OUT/001-clip.mp4
report $OUT/001-clip.mp4"#
        );
        let request = request_with(dir.path(), &script);
        let files = fetch_fitting(&request).await.unwrap();
        assert_eq!(std::fs::metadata(&files[0].path).unwrap().len(), 5_000_000);
    }
}
