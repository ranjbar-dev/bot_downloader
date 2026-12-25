# Security

Strangers send links, those links go to yt-dlp and ffmpeg, and the results are
public for two hours. This is what keeps that safe.

**Links can't become commands.** yt-dlp and ffmpeg get their arguments as a list,
never through a shell, and the link always follows a `--`. File names on disk are
plain ASCII. Output is accepted only from the job's own directory.

**Links can't reach the server itself.** Every link is checked before it's used:
http or https on the usual ports, and a name that leads only to public addresses.
The bot's own web client checks again on every connection, also after redirects.
This matters because a site pattern like `*xhamster*` matches names anyone can
register.

**The service can do very little.** It runs as its own user without privileges,
writes to one directory, and has limits for memory and processes
(`deploy/igsave.service`). yt-dlp has to be writable for updates by the service
itself; a new version is only used if its published checksum matches.

**Direct links can't be guessed.** They contain 144 random bits. They're not
listed anywhere, search engines are told to stay away, and nginx doesn't log them.
Files are always sent as downloads with a fixed type, never shown as a page.

**The dashboard is closed.** Passwords are stored as argon2id hashes, sessions
only as hashes of their tokens. The cookie isn't readable for scripts and isn't
sent by other sites; changes also need a header that only the dashboard sets, and
a matching origin. After five wrong passwords an address has to wait, longer each
time. All sessions end after 30 days, after 7 days without use, and when the
password changes. The page loads nothing from other servers and its policy
forbids inline scripts.

**Secrets stay where they are.** The database and the cookies are readable only for
the service user, although downloads are shared with the Bot API server. The bot
token never appears in the dashboard, and the log replaces tokens and passwords
in addresses before a line is written.

**The Bot API server must stay private.** Its only protection is the bot token in
the address, so it listens on 127.0.0.1 only.

## What is left

- Whoever has a direct link can use it until it ends. That's the point of it. The
  dashboard can switch single links off.
- yt-dlp and ffmpeg process files from strangers. A serious bug in one of them
  could give an attacker what the service user has: the bot token, the cookies
  and the downloads, but not the rest of the server.
- igsave checks where a link leads, but yt-dlp looks names up again by itself and
  follows every redirect. A page could lead it to a service on this machine. The rules
  in `deploy/firewall.nft` stop that in the kernel: the service user reaches nothing on
  this machine or in its network except the Bot API server, the WARP proxy and the
  place that gives out new exits. Never start the Bot API server with
  `--http-stat-port`: its statistics page shows the tokens of all bots to anyone who
  can open it.
- The admin can make the server load any public address and change proxies. Treat
  the dashboard password like a password for the server.
