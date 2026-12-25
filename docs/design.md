# Design

One program holds four things that work on the same data: the bot, the download
queue, the public download links and the dashboard. They share an `App`
(`src/app.rs`) and are ordinary tokio tasks; nothing else has to be running
except Telegram's Bot API server and, for the time of a download, yt-dlp and
ffmpeg.

```
Telegram ── Bot API server ──▶ bot/        checks channel, limits, bans
                 ▲               │
                 │               ▼
                 │             engine/     queue in SQLite, a few jobs at a time
                 │               │
                 │               ▼
                 │             platform/   one module per special site ─▶ yt-dlp
                 │               │
   files by path │               ▼
                 └────────── cache/        one directory per download
                                 │
Browser ─── nginx ────────▶ web/           /d/… links, dashboard, admin API
```

## A request from start to end

1. **A message arrives** (`bot/handlers.rs`). For every link in it: is the site
   known and switched on, is the sender in the channel, has the sender asked too
   often? Each "no" has its own answer.
2. **The request is stored** (`engine/mod.rs`) and the user gets "In queue". The
   combination of chat, message and link is unique in the database: Telegram
   repeats updates it isn't sure about, and that must not download twice.
3. **A job starts** (`engine/job.rs`) when one of the workers is free. If the same
   link was downloaded recently, its files are used again.
4. **The site module fetches the files** into the job's own directory. Most sites
   go straight to yt-dlp; some are looked up first (see [sites.md](sites.md)).
5. **The files are prepared** (`media.rs`): the index of a video moves to the
   front so that it can be played while loading, size and length are read, a
   preview picture is made.
6. **Links are created and everything is sent** (`links.rs`, `bot/send.rs`). A
   single file carries its link as a button. Albums can't have buttons, so a
   message with one button per file follows. What Telegram doesn't take comes as
   a link only, and so does anything Telegram refuses.
7. **The clock starts.** The two hours count from the moment the user has the
   file, not from before a long upload.

## Decisions

**The database is the truth.** Jobs, links, files, users and settings are rows in
SQLite. After a restart, jobs that were running go back into the queue and keep
their message in the chat. A directory in the cache without a row is the rest of
an interrupted download and gets deleted.

**Handling comes before confirming.** Telegram forgets an update once the next
request confirms it. The bot confirms only after it has handled an update, so a
crash in between loses nothing, and the unique key in step 2 catches repeats.

**One lock per download** (`cache.rs`). Whoever downloads or deletes holds it
alone, whoever sends or serves shares it. Two people asking for the same link
cause one download, and nothing is deleted while it's in use. A download through a
link that has already started may finish even after the file is deleted.

**Files live as long as their last link.** A new request for files that are still
there creates a new link and extends their life. A sweeper runs every minute. If
the files outgrow their limit, the oldest go early, and their links say so.

**Helper programs die with their job** (`process.rs`). yt-dlp starts ffmpeg by
itself. Each run gets its own process group; dropping the future kills the whole
group. Time limits and cancelling need no further code, and a forgotten helper
can't keep a job open. The Go version hung forever on exactly that.

**One message, few edits** (`engine/progress.rs`). The progress is looked at every
five seconds and the message changes only if its text does. While Telegram asks
for patience, progress waits and real messages are sent as soon as allowed.

**Paths instead of uploads** (`telegram/api.rs`). Our own Bot API server reads files
by itself, so 2 GB cost this program nothing. Only this module knows the
difference between that and the public server, where files are uploaded.

**Settings apply at once** (`settings.rs`). Start-up settings, which are needed
before the database can be opened, come from the environment. Everything else is
one JSON document in the database, published through a watch channel. Unknown
fields are ignored when loading, so going back to an older version works.

**No framework in the browser build.** The dashboard is plain ES modules on a
vendored preact+htm. `web/kit.js` and `web/kit.css` know nothing about this bot and
can be used for other panels; `docs/kit/demo.html` shows all their parts.
`web/pages/` has one file per page.

**Live updates are a comparison, not a broadcast** (`web/api/events.rs`). Once a
second the server compares what the page shows with what it sent last. That can't
miss a change and is cheap for a handful of admins.

## Data

| Table | Contents |
| --- | --- |
| `users`, `members` | People who wrote to the bot; who is in the gate channel |
| `jobs` | Every request: state, attempts, result, reason for a failure |
| `files` | Downloads on disk, with the details of each file as JSON |
| `links` | Direct links: random token, end, how often and how much was loaded |
| `broadcasts` | Messages to everyone, with a position to continue from |
| `admins`, `sessions` | Dashboard logins; passwords and session tokens only as hashes |
| `kv` | The settings document and the bot token |

The schema is upgraded at start by the list in `store/mod.rs`. Add to that list,
never change an entry. SQL is written only in `src/store/`.

```
/var/lib/igsave/
├── igsave.db      database (only for igsave)
├── cache/<key>/   downloads, readable for the Bot API server's group
├── cookies/       cookies.txt per site (only for igsave)
├── work/<job>/    scratch space, emptied after each job and at start
├── bin/yt-dlp     kept current by igsave itself
└── backups/       database copies made by the installer
```

## Tests

Unit tests sit next to the code and cover everything that parses or decides.
`tests/integration` starts the complete program with a mock Telegram server and a
shell script in the role of yt-dlp, and checks what people would see: messages,
buttons, files, links, limits, restarts, and every call of the dashboard's API.
