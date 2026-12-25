# Settings

## At start: `/etc/igsave/igsave.env`

| Name | Default | Meaning |
| --- | --- | --- |
| `DATA_DIR` | `/var/lib/igsave` | Database, downloads, cookies, yt-dlp |
| `LISTEN` | `127.0.0.1:8090` | Address of the web server; nginx forwards to it |
| `PUBLIC_URL` | `http://` + `LISTEN` | Direct links start with this |
| `BOT_API_URL` | `https://api.telegram.org` | Your own Bot API server. Anything but the default counts as one that can read this program's files |
| `BOT_TOKEN` | – | Used until a token is set in the dashboard |
| `GATE_CHANNEL`, `GATE_INVITE_LINK` | – | Numeric channel id and `https://t.me/…` link. Only count for the very first start |
| `YTDLP_PATH` | `DATA_DIR/bin/yt-dlp` | Another yt-dlp program |
| `WEB_DIR` | – | Reads the dashboard's files from here instead of the built-in ones; for development |
| `LOG` | `info` | Log level, e.g. `debug` or `igsave=debug` |

## In the dashboard

| Setting | Default | Allowed | Meaning |
| --- | --- | --- | --- |
| Links work for | 120 minutes | 1 minute – 7 days | Counted from when the user has the link. The files stay as long |
| Largest file sent in Telegram | 2000 MB | 1 – 2000 MB | Bigger files get only a link. Without an own Bot API server it's 50 MB at most |
| Largest download | 8 GB | up to 200 GB | Bigger files are refused |
| Room for downloads | 30 GB | from 100 MB | Beyond this the oldest files go first |
| Keep free on the disk | 5 GB | from 500 MB | New downloads are refused below this. Running ones stop when only 1 GB is left |
| Downloads at the same time | 3 | 1 – 8 | |
| Waiting requests at most | 50 | 1 – 1000 | Beyond this people read "Bot's busy" |
| Give up a download after | 60 minutes | 1 – 720 | The upload to Telegram doesn't count |
| Requests per person | 30 within 10 minutes | | Links from the cache count too |
| Keep the history for | 90 days | 1 – 3650 | |
| Only for channel members | on, if a channel is set | | The bot has to be an admin of the channel |
| Start message | | up to 3000 characters | With the gate on, a sentence about the channel follows by itself |
| Broadcast speed | 20 per second | 1 – 30 | |
| Sites | all on | | On or off, cookies and proxy for each |
| yt-dlp | daily updates, stable | | Nightly versions fix broken sites sooner |

A new channel makes the bot forget who was a member of the old one.
