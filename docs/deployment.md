# Deployment

Written for Debian 13; Ubuntu works the same way.

## Build

```bash
sudo apt install build-essential        # for SQLite and the TLS library
cargo build --release                   # Rust 1.90 or newer
```

The program is `target/release/igsave`. It needs nothing else to run, but it calls
**ffmpeg** and, through yt-dlp, **deno**. The installer gets both. It downloads
yt-dlp by itself on the first start and updates it every day.

## Telegram's Bot API server

The public Bot API takes files up to 50 MB. Your own copy of the server takes
2000 MB and reads them directly from the disk. Without one, leave `BOT_API_URL` out
and skip this part.

1. Build [tdlib/telegram-bot-api](https://github.com/tdlib/telegram-bot-api) and put
   the program into `/opt/telegram-bot-api/`.
2. Create its user in igsave's group, so that it can read the downloads and nothing
   else: `groupadd --system igsave` and
   `useradd --system --gid igsave --shell /usr/sbin/nologin tgapi`
3. Get `api_id` and `api_hash` from [my.telegram.org](https://my.telegram.org) and
   write them to `/etc/igsave/telegram-bot-api.env` (mode 0600) as
   `TELEGRAM_API_ID=…` and `TELEGRAM_API_HASH=…`.
4. Create `/var/lib/telegram-bot-api/tmp` for that user, then install and start
   `deploy/telegram-bot-api.service`.

A bot belongs to one server at a time. Coming from the public server, log out there
once: `curl https://api.telegram.org/bot<token>/logOut`. Coming from another own
server, stop the bot there first and call `close` on that server:
`curl http://127.0.0.1:8081/bot<token>/close`.

## Install

```bash
sudo deploy/install.sh --prepare target/release/igsave
sudo nano /etc/igsave/igsave.env                            # see settings.md
sudo runuser -u igsave -- igsave admin set-password admin   # then Ctrl+D
sudo systemctl enable --now igsave
curl http://127.0.0.1:8090/healthz                          # {"status":"ok",…}
```

Commands of `igsave` have to run as the service user. As root they would create
files the service can't open, so the program refuses.

## Web server

`deploy/nginx-bot.ranjbar.dev.conf` goes into `/etc/nginx/conf.d/`. It is written for
johnserver, where haproxy stands in front of nginx; its first lines say what to
change on a plain server. What matters if you use something else:

- Forward everything to `127.0.0.1:8090`.
- Set `X-Forwarded-For` to the visitor's address; don't add to what they sent.
- Don't buffer `/d/` and `/api/admin/events`, and allow them to take an hour.
- HTTPS is required: the login cookie isn't accepted without it.
- Don't put a caching proxy like Cloudflare in front of `/d/`. Its free plans don't
  allow large files.

The bot has to be an **admin of the gate channel**, otherwise Telegram doesn't
report who joins and leaves. To find a channel's id, forward one of its messages
to [@RawDataBot](https://t.me/RawDataBot).

## Update

```bash
git pull && cargo build --release
sudo deploy/install.sh target/release/igsave
```

The installer stops the bot (running downloads go back into the queue), copies the
database, swaps the program and waits until the new version reports that it's
healthy. If it doesn't within a minute, the old program and the old database come
back. The last ten copies stay in `/var/lib/igsave/backups`.

## Backup and restore

`/var/lib/igsave/igsave.db` and `/etc/igsave/igsave.env` are all that matters;
downloads are gone after two hours anyway. While the bot is running, use SQLite's
own copy function: `sqlite3 igsave.db ".backup /path/copy.db"`. To restore, stop the
service, put the copy in place of `igsave.db`, delete `igsave.db-wal` and
`igsave.db-shm`, and start again.

## Moving from the Go version

1. Prepare the new server as above, but don't start igsave yet.
2. Use the values from the old `config.env`: `BOT_TOKEN` and `GATE_CHANNEL` stay,
   `GATE_CHANNEL_INVITE_LINK` is now `GATE_INVITE_LINK`. All other old settings are in
   the dashboard now.
3. Stop the old bot, so that only one program uses the token, and call `close` on
   its Bot API server (see above; it answers with an error during the first ten
   minutes after the bot started there).
4. Copy the old `members.db` over and take it in:
   `runuser -u igsave -- igsave import-members members.db`
5. Start igsave. Telegram usually keeps messages for a day, so what people sent in the
   meantime is answered now.

## Watching it

`journalctl -u igsave -f` and the Logs page show the same lines. `/healthz` answers
200 as long as the program and its database work; it says nothing about Telegram,
because a restart wouldn't fix that. The dashboard shows the state of the bot, the
Bot API server and yt-dlp.
