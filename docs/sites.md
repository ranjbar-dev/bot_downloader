# Sites

| Site | How it works |
| --- | --- |
| Instagram | Posts, reels and albums through yt-dlp. Posts with only pictures are saved through yt-dlp's thumbnail option. Links to a profile show a card with picture and numbers |
| X (Twitter), TikTok | yt-dlp |
| YouTube | yt-dlp. Needs deno on the server |
| Facebook | Videos and reels through yt-dlp. Short fb.watch links only open with cookies; the full address works without |
| Reddit | Posts need cookies of an account, because Reddit shows them only to signed-in visitors. Links to a file itself (v.redd.it, i.redd.it) work without |
| Pinterest | Video and picture pins |
| SoundCloud | Songs as M4A or MP3. Songs that need SoundCloud Go are copy-protected |
| Spotify | Spotify's own audio is protected. The bot looks up title and artist and downloads the best match from YouTube as MP3 |
| Pornhub | yt-dlp, taking the best version that still fits into a Telegram upload |
| xHamster | At times the page lists signed addresses that yt-dlp doesn't find; otherwise yt-dlp by itself |
| PornFlip | The page names a playlist that yt-dlp doesn't find |
| Tube8 | The page names an address that lists all versions |
| PornZog | Shows players of other sites; the bot hands those to yt-dlp. Some of them aren't supported |
| XMoviesForYou | Asks the site's own player for the playlist; older posts come from their MixDrop copy |
| wow.xxx, XXBrits, FoxTube, InXXX, FPO | yt-dlp's general support for video pages |

One link brings one post. Albums come complete (Instagram, X, Facebook, Reddit), but
links to playlists, profiles and boards are refused with a message that says so.

In the dashboard's "New link" box the admin can use any address, whether the site
is in this list or not. yt-dlp supports many more.

## When a site stops working

Look at the reason under **Downloads** in the dashboard first.

- **Many downloads fail at once:** update yt-dlp in the settings. Sites change
  often and yt-dlp follows within days; the nightly versions are quicker.
- **"Blocked by the site":** the site doesn't like the server's address. YouTube
  does this to many hosting companies ("Sign in to confirm you're not a bot").
  Add cookies of a spare account, or send the traffic for this site through a
  proxy. Both are under Settings → Sites → Change.
- **"Needs a login":** private or age-restricted posts, and Instagram profiles on
  most servers. Cookies help here too.

Spotify uses what is set for YouTube, because its songs come from there.

Cookies are a `cookies.txt` file exported from a browser that is signed in. Use an
account you can afford to lose: sites sometimes lock accounts used this way.

## Adding a site

If yt-dlp can already download from it, one line in `SITES` in
`src/platform/mod.rs` is enough:

```rust
site("vimeo", "Vimeo", &["vimeo.com", "www.vimeo.com", "player.vimeo.com"], Method::YtDlp),
```

The first name is stored with every download, so never change it later. Hosts are
exact names; a `*` stands for anything, for sites that keep changing their
address. If one post can have several files, put `.album(10)` behind it. Add the label to `SITES` in `web/common.js` too.

If yt-dlp needs help, add a module next to the others. `src/platform/tube8.rs` is a
short example: read the page through `request.web`, find the real address, hand it
to `ytdlp::fetch`, and set a proper title. Keep everything that reads a page in a
small function with a test, because that's what breaks when a site changes.
