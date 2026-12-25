# CLAUDE.md

Guidance for working in this repository. Read `docs/design.md` before changing how
jobs, files or links work.

## Commands

```bash
cargo fmt
cargo clippy --all-targets -- -D warnings       # pedantic is on, see Cargo.toml
cargo test                                      # needs Linux, ffmpeg and DNS
cargo test --lib platform::                     # one part
cargo test --test integration albums            # one integration test
cargo run --example mock_telegram 8099          # mock Telegram server for trying things out
```

All three checks have to pass before a commit. Build and test on Linux: process
groups, file permissions and the integration tests don't exist elsewhere.

## Layout

```
src/app.rs          shared state, start and stop
src/bot/            updates, channel gate, limits, texts, sending
src/engine/         queue, one job from start to end, progress message
src/platform/       sites; ytdlp.rs runs yt-dlp, web.rs reads pages safely
src/cache.rs        download directories, one lock per download
src/links.rs        direct links
src/media.rs        ffmpeg/ffprobe, thumbnails, file names
src/process.rs      runs helper programs in their own process group
src/store/          all SQL, one file per table
src/telegram/       Bot API client, flood control
src/web/            public downloads, sign-in, admin API
web/                dashboard: kit.* is reusable, app.js and pages/ are igsave
tests/integration/  the whole program against a mock Telegram server
deploy/             systemd, nginx, installer
```

## Rules

- **No shell strings.** Helper programs are started through `process::run` with a list
  of arguments. The link comes last, after `--`.
- **Links from users go through `platform::check_public`,** and pages are read with
  `WebClient`, never with a plain reqwest client.
- **Hold the cache lock** of a key while touching its directory: alone for writing and
  deleting, shared for reading (`cache.rs`).
- **SQL only in `src/store/`.** Change the schema by adding to `MIGRATIONS`, never by
  editing an entry.
- **Every message to users starts with an emoji** and lives in `bot/text.rs`.
- **Secrets never get into logs, errors or API answers.** Call `without_url()` on reqwest
  errors: the bot token is part of the address.
- `web/kit.js`, `web/kit.css` and `web/kit-theme.js` stay free of anything specific to this
  bot; other panels use them unchanged. No inline scripts or styles in HTML, the
  content policy forbids them.
- `unwrap` and `expect` only in tests; `unsafe` nowhere.
- Site names in `SITES` are stored in the database. Never rename one.

Deployments are done with `deploy/install.sh` on the server, not by CI.
