//! Media files on disk: what kind they are, their details, a preview picture,
//! and names people can read.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tracing::{debug, warn};

use crate::process::{self, Args};

const FFMPEG: &str = "ffmpeg";
const FFPROBE: &str = "ffprobe";
const PROBE_LIMIT: Duration = Duration::from_secs(60);
const REMUX_LIMIT: Duration = Duration::from_secs(20 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Video,
    Photo,
    Audio,
}

impl MediaKind {
    /// Everything that isn't clearly a picture or music counts as a video.
    pub fn of(path: &Path) -> Self {
        match extension(path).as_str() {
            "jpg" | "jpeg" | "png" | "webp" | "heic" => Self::Photo,
            "mp3" | "m4a" | "opus" | "flac" | "ogg" | "wav" | "aac" => Self::Audio,
            _ => Self::Video,
        }
    }
}

fn extension(path: &Path) -> String {
    path.extension().map(|extension| extension.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

pub fn mime_type(name: &str) -> &'static str {
    match extension(Path::new(name)).as_str() {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "opus" | "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "heic" => "image/heic",
        _ => "application/octet-stream",
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Details {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration: Option<u32>,
}

/// Reads size and length from the file itself; sites often report them wrong.
pub async fn probe(path: &Path) -> Details {
    let mut args = Args::new();
    args.add("-v").add("error");
    args.add("-show_entries").add("stream=codec_type,width,height,duration:stream_side_data=rotation:format=duration");
    args.add("-of").add("json").add(path);
    let output = match tokio::time::timeout(PROBE_LIMIT, process::run(Path::new(FFPROBE), args, |_| {})).await {
        Ok(Ok(output)) if output.success => output.stdout,
        _ => return Details::default(),
    };
    parse_probe(&output)
}

fn parse_probe(json: &str) -> Details {
    #[derive(Deserialize)]
    struct Probe {
        #[serde(default)]
        streams: Vec<Stream>,
        format: Option<Format>,
    }
    #[derive(Deserialize)]
    struct Stream {
        codec_type: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
        duration: Option<String>,
        #[serde(default)]
        side_data_list: Vec<SideData>,
    }
    #[derive(Deserialize)]
    struct SideData {
        rotation: Option<f64>,
    }
    #[derive(Deserialize)]
    struct Format {
        duration: Option<String>,
    }

    let Ok(probe) = serde_json::from_str::<Probe>(json) else {
        return Details::default();
    };
    let video =
        probe.streams.iter().find(|stream| stream.codec_type.as_deref() == Some("video") && stream.width.is_some());
    let duration = probe
        .format
        .and_then(|format| format.duration)
        .or_else(|| probe.streams.iter().find_map(|stream| stream.duration.clone()))
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
        .map(|seconds| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "checked to be small and positive"
            )]
            let rounded = seconds.min(1e9).round() as u32;
            rounded.max(1)
        });
    let (mut width, mut height) = video.map_or((None, None), |stream| (stream.width, stream.height));
    // Phones store upright videos sideways with a note to turn them.
    let turned = video.is_some_and(|stream| {
        stream
            .side_data_list
            .iter()
            .filter_map(|data| data.rotation)
            .any(|angle| (angle.abs() % 180.0 - 90.0).abs() < 1.0)
    });
    if turned {
        std::mem::swap(&mut width, &mut height);
    }
    Details { width, height, duration }
}

/// Small JPEG preview for a video, within Telegram's limits (320 px, 200 KB).
pub async fn make_thumbnail(video: &Path, target: &Path, duration: Option<u32>) -> bool {
    let at = duration.map_or(0, |seconds| (seconds / 10).min(10));
    for position in [at, 0] {
        let mut args = Args::new();
        args.add("-v").add("error").add("-y");
        args.add("-ss").add(position.to_string()).add("-i").add(video);
        args.add("-frames:v").add("1");
        args.add("-vf").add("scale=320:320:force_original_aspect_ratio=decrease");
        args.add("-q:v").add("5").add("-f").add("mjpeg").add(target);
        let made = matches!(
            tokio::time::timeout(PROBE_LIMIT, process::run(Path::new(FFMPEG), args, |_| {})).await,
            Ok(Ok(output)) if output.success
        );
        let size = tokio::fs::metadata(target).await.map_or(0, |info| info.len());
        if made && size > 0 && size <= 200 * 1024 {
            return true;
        }
        if at == 0 {
            break;
        }
    }
    debug!(video = %video.display(), "no preview picture");
    let _ = tokio::fs::remove_file(target).await;
    false
}

/// Rewrites an MP4 without re-encoding so that its index comes first.
///
/// Some sites serve fragmented files, or files with the index at the end.
/// Telegram plays those, but people can't skip around in them, and a browser
/// has to load the whole file first.
pub async fn make_streamable(path: &Path) {
    if extension(path) != "mp4" || matches!(is_streamable_mp4(path).await, Ok(true)) {
        return;
    }
    let mut remuxed = path.as_os_str().to_owned();
    remuxed.push(".faststart.mp4");
    let remuxed = PathBuf::from(remuxed);
    let mut args = Args::new();
    args.add("-v").add("error").add("-y").add("-i").add(path);
    args.add("-c").add("copy").add("-movflags").add("+faststart").add(&remuxed);
    let result = tokio::time::timeout(REMUX_LIMIT, process::run(Path::new(FFMPEG), args, |_| {})).await;
    let problem = match result {
        Ok(Ok(output)) if output.success => match tokio::fs::rename(&remuxed, path).await {
            Ok(()) => return,
            Err(error) => error.to_string(),
        },
        Ok(Ok(output)) => output.stderr,
        Ok(Err(error)) => error.to_string(),
        Err(_) => "took too long".to_owned(),
    };
    warn!(file = %path.display(), problem = %problem.trim(), "couldn't make the video streamable, using it as it is");
    let _ = tokio::fs::remove_file(&remuxed).await;
}

/// Looks at the outer structure of an MP4: the index ("moov") must come before
/// the data ("mdat"), and there must be no fragments ("moof").
async fn is_streamable_mp4(path: &Path) -> std::io::Result<bool> {
    let mut file = tokio::fs::File::open(path).await?;
    let length = file.metadata().await?.len();
    let mut position = 0;
    let mut index_seen = false;
    while position + 8 <= length {
        file.seek(std::io::SeekFrom::Start(position)).await?;
        let mut header = [0_u8; 8];
        file.read_exact(&mut header).await?;
        let mut size = u64::from(u32::from_be_bytes([header[0], header[1], header[2], header[3]]));
        match &header[4..8] {
            b"moov" => index_seen = true,
            b"mdat" => return Ok(index_seen),
            b"moof" => return Ok(false),
            _ => {}
        }
        match size {
            0 => break,
            1 => size = file.read_u64().await?,
            _ => {}
        }
        if size < 8 {
            break;
        }
        position = position.saturating_add(size);
    }
    Ok(false)
}

/// One line without links; posts often end with a link to themselves. None if
/// nothing readable is left.
pub fn clean_title(title: &str) -> Option<String> {
    let words = title
        .split_whitespace()
        .filter(|word| !word.starts_with("https://") && !word.starts_with("http://"))
        .collect::<Vec<_>>()
        .join(" ");
    let title = words.trim_matches(|letter: char| letter == '-' || letter.is_whitespace());
    (!title.is_empty()).then(|| title.to_owned())
}

/// Turns a title into a file name that works on every system.
pub fn readable_name(title: Option<&str>, fallback: &str, extension: &str) -> String {
    const LONGEST: usize = 120;
    let clean = |text: &str| {
        let replaced: String = text
            .chars()
            .map(|letter| match letter {
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
                letter if letter.is_control() => ' ',
                // Invisible marks that can make a name read backwards.
                '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}' => ' ',
                letter => letter,
            })
            .collect();
        let mut name = String::new();
        for letter in replaced.split_whitespace().collect::<Vec<_>>().join(" ").chars() {
            if name.len() + letter.len_utf8() > LONGEST {
                break;
            }
            name.push(letter);
        }
        name.trim_matches(|letter: char| letter == '.' || letter == '-' || letter.is_whitespace()).to_owned()
    };
    let mut name = title.and_then(clean_title).map(|title| clean(&title)).unwrap_or_default();
    if name.is_empty() {
        name = clean(fallback);
    }
    if name.is_empty() {
        "download".clone_into(&mut name);
    }
    if extension.is_empty() { name } else { format!("{name}.{extension}") }
}

/// Appends " (2)", " (3)" to names that occur more than once in a download.
pub fn make_unique(names: &mut [String]) {
    let count = names.len();
    let mut taken = HashSet::new();
    for name in names {
        if !taken.contains(&name.to_lowercase()) {
            taken.insert(name.to_lowercase());
            continue;
        }
        let (stem, extension) = name.rsplit_once('.').map_or((name.as_str(), ""), |(stem, ext)| (stem, ext));
        let dot = if extension.is_empty() { "" } else { "." };
        let next = (2..=count + 1)
            .map(|number| format!("{stem} ({number}){dot}{extension}"))
            .find(|candidate| !taken.contains(&candidate.to_lowercase()));
        if let Some(next) = next {
            taken.insert(next.to_lowercase());
            *name = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_types() {
        assert_eq!(MediaKind::of(Path::new("/a/b.MP4")), MediaKind::Video);
        assert_eq!(MediaKind::of(Path::new("b.webp")), MediaKind::Photo);
        assert_eq!(MediaKind::of(Path::new("b.mp3")), MediaKind::Audio);
        assert_eq!(MediaKind::of(Path::new("noextension")), MediaKind::Video);
        assert_eq!(mime_type("x.MP4"), "video/mp4");
        assert_eq!(mime_type("x.html"), "application/octet-stream");
    }

    #[test]
    fn reads_probe_output() {
        let details = parse_probe(
            r#"{"streams":[{"codec_type":"audio","duration":"9.0"},{"codec_type":"video","width":1920,"height":1080,
                "side_data_list":[{"rotation":-90}]}],"format":{"duration":"12.6"}}"#,
        );
        assert_eq!(details, Details { width: Some(1080), height: Some(1920), duration: Some(13) });
        assert_eq!(parse_probe("not json"), Details::default());
        let short = parse_probe(r#"{"streams":[{"codec_type":"video","width":2,"height":2,"duration":"0.2"}]}"#);
        assert_eq!(short.duration, Some(1));
    }

    #[test]
    fn readable_names_are_safe() {
        assert_eq!(readable_name(Some("What? A/B: \"test\""), "id", "mp4"), "What A B test.mp4");
        assert_eq!(readable_name(Some("  ..  "), "x-123", "mp4"), "x-123.mp4");
        assert_eq!(readable_name(None, "", "mp3"), "download.mp3");
        assert_eq!(readable_name(Some("سلام دنیا 🌍"), "id", "mp4"), "سلام دنیا 🌍.mp4");
        assert_eq!(readable_name(Some("evil\u{202e}4pm.exe"), "id", "mp4"), "evil 4pm.exe.mp4");
        assert_eq!(readable_name(Some("name - https://t.co/abc"), "id", "mp4"), "name.mp4");
        let long = readable_name(Some(&"ب".repeat(300)), "id", "mp4");
        assert!(long.len() <= 124, "{}", long.len());
    }

    #[test]
    fn titles_lose_their_links() {
        assert_eq!(clean_title("name - https://t.co/abc").as_deref(), Some("name"));
        assert_eq!(clean_title(" two\n lines ").as_deref(), Some("two lines"));
        assert_eq!(clean_title("https://t.co/abc"), None);
    }

    #[test]
    fn repeated_names_get_numbers() {
        let mut names = ["A.mp4", "a.mp4", "A.mp4", "B", "B"].map(String::from);
        make_unique(&mut names);
        assert_eq!(names, ["A.mp4", "a (2).mp4", "A (3).mp4", "B", "B (2)"]);
    }

    /// Name and length of the parts of an MP4 file.
    type Parts<'a> = &'a [(&'a [u8; 4], usize)];

    fn boxes(parts: Parts<'_>) -> Vec<u8> {
        let mut data = Vec::new();
        for (name, extra) in parts {
            data.extend(u32::try_from(8 + extra).unwrap().to_be_bytes());
            data.extend(*name);
            data.extend(vec![0; *extra]);
        }
        data
    }

    #[tokio::test]
    async fn recognises_streamable_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp4");
        let cases: [(Parts<'_>, bool); 4] = [
            (&[(b"ftyp", 4), (b"moov", 40), (b"free", 0), (b"mdat", 99)], true),
            (&[(b"ftyp", 4), (b"mdat", 99), (b"moov", 40)], false),
            (&[(b"ftyp", 4), (b"moov", 40), (b"moof", 8), (b"mdat", 99)], false),
            (&[(b"ftyp", 4)], false),
        ];
        for (parts, expected) in cases {
            std::fs::write(&path, boxes(parts)).unwrap();
            assert_eq!(is_streamable_mp4(&path).await.unwrap(), expected, "{parts:?}");
        }
        std::fs::write(&path, b"junk").unwrap();
        assert!(!is_streamable_mp4(&path).await.unwrap());
    }
}
