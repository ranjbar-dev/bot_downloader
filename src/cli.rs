//! The command line.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail, ensure};

use crate::app::App;
use crate::config::Config;
use crate::logs::LogBuffer;
use crate::store::Db;
use crate::util::now;
use crate::web::auth;

const HELP: &str = "\
igsave - Telegram downloader bot with direct links and a dashboard

Usage:
  igsave run                              start the bot and the dashboard
  igsave admin set-password <user>        create a dashboard login or change its
                                          password (read from standard input)
  igsave import-members <members.db>      take over channel members from the old
                                          Go version
  igsave version

Options:
  --env-file <file>    read settings from this file; without it, the environment
                       and then /etc/igsave/igsave.env are used

Run everything as the service user, for example:
  runuser -u igsave -- igsave admin set-password admin
";

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Run,
    SetPassword(String),
    ImportMembers(PathBuf),
    Version,
    Help,
}

pub fn main(args: impl Iterator<Item = OsString>) -> anyhow::Result<()> {
    let (command, env_file) = parse(args)?;
    match command {
        Command::Help => print!("{HELP}"),
        Command::Version => println!("igsave {}", env!("CARGO_PKG_VERSION")),
        command => {
            let config = Config::load(env_file.as_deref())?;
            tokio::runtime::Runtime::new()?.block_on(execute(command, config))?;
        }
    }
    Ok(())
}

async fn execute(command: Command, config: Config) -> anyhow::Result<()> {
    match command {
        Command::Run => App::open(config, LogBuffer::install()).await?.run().await,
        Command::SetPassword(username) => {
            let db = open_db(&config)?;
            let mut password = String::new();
            std::io::stdin().take(4096).read_to_string(&mut password).context("can't read the password")?;
            let password = password.trim_end_matches(['\r', '\n']).to_owned();
            auth::check_new_password(&password).map_err(|problem| anyhow::anyhow!(problem))?;
            let hash = auth::hash_password(password).await?;
            db.set_admin(username.clone(), hash, now()).await?;
            println!("Password saved for {username}. Earlier logins have ended.");
            Ok(())
        }
        Command::ImportMembers(path) => {
            ensure!(path.is_file(), "{} doesn't exist", path.display());
            let count = open_db(&config)?.import_members(path).await?;
            println!("Took over {count} channel members.");
            Ok(())
        }
        Command::Version | Command::Help => Ok(()),
    }
}

/// Files made by root would lock out the service, so this refuses to try.
fn open_db(config: &Config) -> anyhow::Result<Db> {
    std::fs::create_dir_all(&config.data_dir).with_context(|| format!("can't create {}", config.data_dir.display()))?;
    check_owner(&config.data_dir)?;
    Db::open(&config.db_path()).context("can't open the database")
}

#[cfg(unix)]
fn check_owner(dir: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let owner = std::fs::metadata(dir)?.uid();
    let me = nix::unistd::geteuid().as_raw();
    if me == 0 && owner != 0 {
        bail!("run this as the owner of {}, for example: runuser -u igsave -- igsave ...", dir.display());
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_owner(_: &Path) -> anyhow::Result<()> {
    Ok(())
}

fn parse(args: impl Iterator<Item = OsString>) -> anyhow::Result<(Command, Option<PathBuf>)> {
    let mut words = Vec::new();
    let mut env_file = None;
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--env-file") => env_file = Some(PathBuf::from(args.next().context("--env-file needs a file name")?)),
            Some("--help" | "-h") => return Ok((Command::Help, None)),
            Some("--version" | "-V") => return Ok((Command::Version, None)),
            _ => words.push(arg),
        }
    }
    let texts: Vec<_> = words.iter().map(|word| word.to_string_lossy()).collect();
    let texts: Vec<&str> = texts.iter().map(AsRef::as_ref).collect();
    let command = match texts.as_slice() {
        ["run"] => Command::Run,
        ["admin", "set-password", username] => {
            let username = username.trim();
            let plain = |letter: char| letter.is_ascii_alphanumeric() || "._-@".contains(letter);
            ensure!(
                (1..=64).contains(&username.len()) && username.chars().all(plain),
                "a user name may only contain letters, digits and . _ - @"
            );
            Command::SetPassword(username.to_owned())
        }
        ["import-members", _] => Command::ImportMembers(PathBuf::from(&words[1])),
        ["version"] => Command::Version,
        [] | ["help"] => Command::Help,
        _ => bail!("unknown command, see igsave --help"),
    };
    Ok((command, env_file))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &[&str]) -> anyhow::Result<(Command, Option<PathBuf>)> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn commands() {
        assert_eq!(parsed(&["run"]).unwrap(), (Command::Run, None));
        assert_eq!(
            parsed(&["--env-file", "/x", "admin", "set-password", "me"]).unwrap(),
            (Command::SetPassword("me".into()), Some("/x".into()))
        );
        assert_eq!(parsed(&["import-members", "/m.db"]).unwrap().0, Command::ImportMembers("/m.db".into()));
        assert_eq!(parsed(&[]).unwrap().0, Command::Help);
        assert_eq!(parsed(&["run", "--help"]).unwrap().0, Command::Help);
        for wrong in [&["walk"][..], &["admin"], &["admin", "set-password", "a b"], &["--env-file"]] {
            assert!(parsed(wrong).is_err(), "{wrong:?}");
        }
    }
}
