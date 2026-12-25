# igsave

A Telegram bot that turns links into files. Send it a post from Instagram, X,
TikTok, YouTube, Facebook, Pinterest, SoundCloud, Spotify and [more sites](docs/sites.md), and it sends the
video, pictures or song back into the chat, together with a **direct download
link** that works for two hours. One program, written in Rust, does everything:
the bot, the download links and a dashboard for its admin.

- **In the chat:** the best available quality, albums, audio with title and
  artist, progress in a single message that updates itself.
- **Direct links:** `https://your.domain/d/<random>/<name>`. Downloads can be
  paused and resumed. Files over 2 GB, which Telegram doesn't take, come as a
  link only. When a link ends, its files are deleted.
- **Channel gate:** if you want, only members of your Telegram channel can use
  the bot. Joining and leaving take effect at once.
- **Dashboard:** queue with live progress, history with reasons for failures,
  files on disk, users and bans, broadcasts, all settings, logs, and a box that
  turns any link into a direct download without Telegram.

## Run it

You need a Debian or Ubuntu server, a domain, a bot token from
[@BotFather](https://t.me/BotFather), and for files over 50 MB your own
[Bot API server](docs/deployment.md#telegrams-bot-api-server).

```bash
cargo build --release
sudo deploy/install.sh --prepare target/release/igsave
sudo nano /etc/igsave/igsave.env
sudo runuser -u igsave -- igsave admin set-password admin
sudo systemctl enable --now igsave
```

The last step but one reads the password from the keyboard; finish with Ctrl+D.
Then put nginx in front of it. [docs/deployment.md](docs/deployment.md) explains
every step, updates and moving from the old Go version.

## Work on it

```bash
cargo test                                      # needs ffmpeg and DNS
cargo clippy --all-targets -- -D warnings
cargo fmt
```

The tests start the whole program against a mock Telegram server. The same
server runs on its own for trying things out by hand:

```bash
cargo run --example mock_telegram 8099          # prints a bot token to use
DATA_DIR=/tmp/igsave BOT_API_URL=http://127.0.0.1:8099 BOT_TOKEN=... \
    WEB_DIR=web cargo run -- run
```

With `WEB_DIR=web` the dashboard's files are read from disk, so a reload in the
browser shows every change. There is no build step for the frontend.

## Documentation

| File | What it answers |
| --- | --- |
| [docs/design.md](docs/design.md) | How it works inside, and why it is built this way |
| [docs/deployment.md](docs/deployment.md) | Installing, updating, backups, moving from the Go version |
| [docs/settings.md](docs/settings.md) | Every setting and its limits |
| [docs/sites.md](docs/sites.md) | Supported sites, what to do when one stops working, adding one |
| [docs/security.md](docs/security.md) | What is protected against what |
