//! Runs helper programs (yt-dlp, ffmpeg) safely.
//!
//! Arguments are always passed as a list, never through a shell, so nothing in
//! a link can turn into a command. Each program gets its own process group, and
//! dropping the future returned by [`run`] kills the whole group. That is how
//! time limits and cancelling work: yt-dlp starts ffmpeg by itself, and killing
//! only yt-dlp would leave ffmpeg running and keep its output pipes open, which
//! used to hang downloads forever.

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

/// Longest output kept in memory per stream; the end matters most.
const KEEP: usize = 256 * 1024;
/// How long leftover helpers may hold the output open after the main program ended.
const DRAIN: Duration = Duration::from_secs(3);

/// A list of arguments, plus environment and working directory.
#[derive(Debug, Default)]
pub struct Args {
    list: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
}

impl Args {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, value: impl AsRef<OsStr>) -> &mut Self {
        self.list.push(value.as_ref().to_owned());
        self
    }

    pub fn extend<T: AsRef<OsStr>>(&mut self, values: impl IntoIterator<Item = T>) -> &mut Self {
        for value in values {
            self.add(value);
        }
        self
    }

    pub fn env(&mut self, key: &str, value: impl AsRef<OsStr>) -> &mut Self {
        self.env.push((key.into(), value.as_ref().to_owned()));
        self
    }

    #[cfg(test)]
    pub fn texts(&self) -> Vec<String> {
        self.list.iter().map(|value| value.to_string_lossy().into_owned()).collect()
    }
}

#[derive(Debug)]
pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

enum Line {
    Out(String),
    Err(String),
}

/// Runs a program to its end. `on_line` sees each line of standard output as it
/// appears. Set a time limit by wrapping the call in `tokio::time::timeout`.
pub async fn run(program: &Path, args: Args, mut on_line: impl FnMut(&str) + Send) -> std::io::Result<Output> {
    let mut command = Command::new(program);
    command
        .args(&args.list)
        .envs(args.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);

    let mut child = command
        .spawn()
        .map_err(|error| std::io::Error::new(error.kind(), format!("can't start {}: {error}", program.display())))?;
    let mut group = Group::of(&child);

    let (sender, mut lines) = mpsc::channel(64);
    if let Some(stdout) = child.stdout.take() {
        tokio::spawn(read_lines(stdout, sender.clone(), Line::Out));
    }
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(read_lines(stderr, sender.clone(), Line::Err));
    }
    drop(sender);

    let mut output = Output { success: false, stdout: String::new(), stderr: String::new() };
    let mut collect = |line| match line {
        Line::Out(text) => {
            on_line(&text);
            keep(&mut output.stdout, &text);
        }
        Line::Err(text) => keep(&mut output.stderr, &text),
    };

    let status = loop {
        tokio::select! {
            Some(line) = lines.recv() => collect(line),
            status = child.wait() => break status?,
        }
    };
    // Helpers that outlive the main program are of no use to anyone.
    group.kill();
    let _ = tokio::time::timeout(DRAIN, async {
        while let Some(line) = lines.recv().await {
            collect(line);
        }
    })
    .await;
    output.success = status.success();
    Ok(output)
}

async fn read_lines(stream: impl AsyncRead + Unpin, sender: mpsc::Sender<Line>, wrap: fn(String) -> Line) {
    let mut reader = BufReader::new(stream);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&buffer).trim_end_matches(['\r', '\n']).to_owned();
        if sender.send(wrap(text)).await.is_err() {
            return;
        }
    }
}

fn keep(text: &mut String, line: &str) {
    text.push_str(line);
    text.push('\n');
    if text.len() > 2 * KEEP {
        let mut cut = text.len() - KEEP;
        while !text.is_char_boundary(cut) {
            cut += 1;
        }
        text.drain(..cut);
    }
}

/// Kills the whole process group when dropped.
struct Group {
    #[cfg(unix)]
    leader: Option<nix::unistd::Pid>,
}

impl Group {
    #[cfg(unix)]
    fn of(child: &tokio::process::Child) -> Self {
        Self { leader: child.id().and_then(|id| i32::try_from(id).ok()).map(nix::unistd::Pid::from_raw) }
    }

    #[cfg(not(unix))]
    fn of(_: &tokio::process::Child) -> Self {
        Self {}
    }

    fn kill(&mut self) {
        #[cfg(unix)]
        if let Some(leader) = self.leader.take() {
            let _ = nix::sys::signal::killpg(leader, nix::sys::signal::Signal::SIGKILL);
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::time::Instant;

    use super::*;

    fn shell(script: &str) -> Args {
        let mut args = Args::new();
        args.add("-c").add(script);
        args
    }

    #[tokio::test]
    async fn collects_output_and_status() {
        let mut seen = Vec::new();
        let output = run(Path::new("sh"), shell("echo one; echo two; echo bad >&2; exit 3"), |line| {
            seen.push(line.to_owned());
        })
        .await
        .unwrap();
        assert!(!output.success);
        assert_eq!(seen, ["one", "two"]);
        assert_eq!((output.stdout.as_str(), output.stderr.as_str()), ("one\ntwo\n", "bad\n"));
    }

    #[tokio::test]
    async fn arguments_are_not_interpreted() {
        let mut args = Args::new();
        args.add("$(id)").add("; rm -rf /").add("`x`");
        let output = run(Path::new("echo"), args, |_| {}).await.unwrap();
        assert_eq!(output.stdout, "$(id) ; rm -rf / `x`\n");
    }

    /// The old bot hung here: the helper kept the pipe open after the limit.
    #[tokio::test]
    async fn time_limit_kills_helpers_too() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("alive");
        let script = format!("(sleep 2; touch '{}') & sleep 30", marker.display());
        let started = Instant::now();
        let result =
            tokio::time::timeout(Duration::from_millis(300), run(Path::new("sh"), shell(&script), |_| {})).await;
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(!marker.exists(), "the helper survived");
    }

    #[tokio::test]
    async fn leftover_helpers_do_not_block_the_result() {
        let started = Instant::now();
        let output = run(Path::new("sh"), shell("sleep 30 & echo done"), |_| {}).await.unwrap();
        assert!(output.success);
        assert_eq!(output.stdout, "done\n");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn missing_program_is_an_error() {
        let error = run(Path::new("/nonexistent/yt-dlp"), Args::new(), |_| {}).await.unwrap_err();
        assert!(error.to_string().contains("yt-dlp"));
    }

    #[test]
    fn keeps_only_the_end_of_long_output() {
        let mut text = String::new();
        for _ in 0..10_000 {
            keep(&mut text, &"é".repeat(50));
        }
        assert!(text.len() <= 2 * KEEP + 200);
    }
}
