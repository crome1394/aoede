# Architecture

How Aoede works inside. For what is planned, see
[docs/plan.md](docs/plan.md).

## Shape

One process: an axum HTTP server with one SQLite connection behind a
mutex, the web UI embedded in the binary, and `ffmpeg` run as a separate
program for reading, checking and converting audio.

```
browser ──HTTP──▶ serve (limits) ──▶ guard (who, host, headers) ──▶ router
                                                                    ├─ /api/*  JSON (api)
                                                                    └─ /*      web UI files (web)
```

## Modules

| Module | Does |
|---|---|
| `main.rs` | Command line, settings file, starting the server |
| `lib.rs` | `App` (shared state) and the router |
| `config.rs` | Settings from `AOEDE_*` variables; address ranges |
| `serve.rs` | Accepts connections with a cap and a header deadline |
| `guard.rs` | Per request: allowed addresses, host names, real client address behind a proxy, security headers (CSP) |
| `db.rs` | Opening the database, schema upgrades, the data-folder lock |
| `api.rs` | JSON endpoints: libraries, scans, songs, playing, queue, network, plays and ratings; the session and same-site checks wrap them all |
| `account.rs` | Signing in and out by name, setting the first admin's password with a setup code, devices, the activity log, the people API; the `require` (session, who), `need_*` (permission) and `same_site` (cross-site) middleware |
| `users.rs` | People: names, permissions (admin, add music, fix the library), passwords; adding, changing and removing, keeping at least one admin |
| `auth.rs` | Passwords (Argon2id), session tokens (only their SHA-256 is stored), setup codes, the wrong-guess limiter |
| `playlists.rs` | Plain, folder and smart playlists; rules compiled to SQL (fields are a fixed list, values only ever parameters); `members` gives any playlist as a subquery of track ids for `browse::Filter`; `.m3u` import and export |
| `chapters.rs` | Chapters of long files: cue sheets (any FILE line naming the file, or a sheet of the same name; UTF-8 or Windows-1252) and chapters inside files via ffprobe; the scan's chapter pass |
| `inbox.rs` | Uploads on Aoede's own disk: written to a `.part` file and renamed when whole, tags read, duplicates found; extras (cue sheets, pictures) follow their music |
| `names.rs` | Naming templates (`{albumartist}/[{year} - ]{album}/…`) and the rules for any path Aoede writes |
| `changes.rs` | Change plans, the only code that writes into a library: copy beside, read back and compare SHA-256, hard-link into place (never over a file), log; recovery after a restart |
| `adding.rs` | The API for the inbox, plans and the change log |
| `backup.rs` | Database backups: `VACUUM INTO`, checked, kept per kind; restore |
| `export.rs` | Export and import of ratings, plays and playlists as JSON; finds songs by path, then tags |
| `download.rs` | Playlist downloads: a stored (uncompressed) zip written as it is sent, with an `.m3u8` |
| `keeping.rs` | The API for backups, export/import and downloads |
| `levels.rs` | Volume levelling: a song's gain from its ReplayGain tags or its measured loudness, and its album's |
| `health.rs` | Library health: the damage check (`Checker`, ffmpeg and `flac -t`), leftovers recorded by scans, the report, forgetting missing songs, merging a duplicate's plays into the copy kept |
| `stats.rs` | Plays, skips, ratings and loved songs; the play rule |
| `browse.rs` | Queries of the library view: song list (filter, sort, page), column browser, albums, search |
| `group.rs` | Album and album-artist grouping, sort keys; run after every scanned folder |
| `art.rs` | Album art thumbnails (embedded cover, else folder picture), cached in `AOEDE_DATA/art` |
| `stream.rs` | Sending songs: files as they are with byte ranges, or converted by ffmpeg from a start time |
| `guess.rs` | Title, artist and album from a file name, for files without tags; stored in `guess_*` columns by `group::regroup` |
| `info.rs` | Everything about one track for the info window: stored columns, the file now, ffprobe's report |
| `wave.rs` | Waveforms: ffmpeg decodes to 4 kHz mono, 1,000 loudness bars, kept in the `waves` table with the file's time; made on first request, or by scans of libraries with `waveforms` on (after the tag pass, `nice -n 19`) |
| `library.rs` | Libraries: adding, folders to skip, summaries |
| `scan.rs` | Scanning a library into the database; progress; the scan lock |
| `tags.rs` | Reading one file: tags and audio details (lofty, else ffprobe), fingerprint |
| `web.rs` | Serves `web/`: from disk in debug builds, embedded in release builds |

## Data

- `AOEDE_DATA` (default `/var/lib/aoede`) holds `aoede.db` (SQLite, WAL)
  and `aoede.lock`. Music is never stored there.
- The schema version is `PRAGMA user_version`; `db::migrate` applies each
  missing step in its own transaction. A newer database is refused.
- A second server on the same data folder is refused (`aoede.lock`).
- Schema 5 added `sessions`, `user_tracks` (rating, loved, plays, skips,
  last played), `plays` (every listen) and `activity` (sign-ins and other
  account events, kept a year).
- Schema 11 added `users` (name, Argon2id password, `admin`, `add_music`,
  `fix_library`). Each person's data carries their id: `user_tracks` is
  keyed by (user, track), `plays.user_id`, `playlists.owner`,
  `sessions.user_id`, `activity.user_id`, and the queue is the settings
  `queue.tracks.<id>` and `queue.place.<id>`. Upgrading made the old
  password and everything kept so far user 1's, named "admin".
- Tables: `libraries`; `folders` (each folder's modified time, so a quick
  scan knows which changed, and its cover picture); `tracks` (one row per
  music file, see below).

## Scanning

- Runs in its own thread on its own database connection, one at a time
  (`scan.lock`, shared with `aoede scan`).
- Walks the library: hidden folders and NAS housekeeping (`.x`, `@x`,
  `#x`) and the library's skipped folders are left out. A quick scan
  re-reads only folders whose modified time changed; a full scan checks
  every file's size and modified time. A file is read only when it is new
  or changed.
- Each folder is written in one transaction together with its modified
  time, so a stopped scan resumes where it stopped.
- **Track identity.** A track's row id never changes. A changed file at the
  same path updates its row. A new file whose size and fingerprint (a hash
  of two 4 KiB blocks from the middle of the file, `tags::fingerprint`)
  match a track that is missing, or whose file no longer exists, is that
  track moved: its row gets the new path. A file that is gone is marked
  `missing`, never deleted.
- After each folder, `group::regroup` works out every track's album group
  (`group_artist`, `group_album`) and sort keys. A full scan regroups
  everything, so a change to the grouping rules reaches old tracks.
- **Empty share.** If the library folder cannot be opened, or is empty while
  tracks were known, the scan stops and changes nothing.

## Browsing

- Songs are fetched a page (200) at a time; the page draws only the rows
  on screen (`web/js/tracklist.js`). Each sort order has a matching index,
  so a deep page in a big library does not sort the table.
- Search uses an FTS5 index (`tracks_fts`) kept in step with `tracks` by
  triggers. Every typed word becomes a quoted prefix term, so search syntax
  is never passed through.
- Album art is resized to 64–600 px JPEGs on first request (with decoder
  size limits, as pictures come from files anyone could have made) and
  served with an `ETag`.

## Playing

- `GET /api/play/{id}` says how a song will arrive (`direct`, `flac`,
  `mp3` or `opus`) and where from; `GET /api/stream/{id}` sends it.
  Whether an MP4 file is AAC or ALAC is asked of ffprobe.
- A converted stream has no byte positions, so the page seeks by asking
  for a new stream with `?start=` and adds that start to the element's
  time. ffmpeg is killed when the browser stops reading (`kill_on_drop`),
  and a semaphore caps conversions at three.
- The queue is two settings rows: `queue.tracks` (the ids, written when
  the queue changes) and `queue.place` (current index and position,
  written every 15 s, on pause and when the page closes).

## Playlists

Every playlist comes down to a subquery of track ids (`playlists::members`),
which the views use as one more filter, so a playlist can be browsed,
searched and sorted like the library. A folder is the union of what is in
it. Smart playlists run their rules each time (they are a few tens of
milliseconds on 150,000 songs); a random limit uses a stored seed, so the
pick holds still until "Pick again". A playlist rule may name another
playlist; one that would include itself is refused. Songs in a plain
playlist are `playlist_items` rows (`position` orders them; a song is in
it once), keyed by track id so they survive rescans.

## Mixes

After the tags of a library, the scan finds chapters for songs that are
new or changed: `chapter_checks` keeps each song's file and folder times,
so a new or edited cue sheet (which changes the folder) is noticed, and an
unchanged library costs one query. Cue sheets are read once per folder;
only files of 10 minutes or more (and `.m4b`) are opened with ffprobe. The
page gets a song's chapters with the stream (`/api/play/{id}`), with
`resumes` and `resume_ms`. While such a song plays, the page reports its
place with the queue's (every 15 s, on pause and on leaving), and
`stats::remember` keeps it unless it is in the first 15 s or the last 30.

## Adding music

Uploads stream straight to disk (`DefaultBodyLimit` is lifted for that
one route; a `Content-Length` is required and checked, and 1 GB of free
space is always kept). Planning writes nothing: it checks each library
(`library::writable` looks at the mount flags, permission and owner
without writing), each path (`names::check`), and that nothing is at the
destination. Applying takes the scan lock and works one file at a time
(see `changes.rs`); the folders that received files are indexed with the
scanner's own folder code, then chapters are looked for, and only then do
the uploads leave the inbox. Step rows record each copy's temporary name,
so one cut off by a restart is removed at the next start.

## Library health

The damage check runs in its own thread with its own connection, one file
at a time under `nice`, and records a verdict per song with the file's
mtime in `track_checks`, so only new or changed files are checked again.
ffmpeg runs with `-xerror` and `-progress`, so a fault stops it and the
last position reported is where the damage starts; a file that decodes
cleanly but comes up more than 2% short of its header's length is cut off.
The report is built from the database alone (well under a second on
150,000 songs, on its own connection). Moving to the trash is a change
plan step (`changes::trash_file`: a rename into `.aoede-trash/plan-N/`,
never over a file); the song's row goes, after its plays, rating and
playlist places have moved to the copy kept (`health::merge_into`).

## Playback: gapless and levelling

`web/js/sound.js` owns two audio elements. The player plays one and,
20 seconds from the end, points the other at the next song in the queue
(`prepare`); when the first ends, or Next is pressed, they swap
(`handOver`) and the new one is already buffered. Once something has
been played, each element runs through its own Web Audio gain (the song's
level), then a master gain (the volume), then the analyser the visualizer
reads. The level is `10^(dB/20)`, from the album's or the song's gain
(`levels::of`, sent with `/play`), capped so the true peak stays under
full scale. The damage check's ffmpeg pass also runs the `ebur128` filter,
so measuring loudness costs no extra read of the file.

## Plays and ratings

The player counts the seconds it really plays (time updates while
playing; jumps are seeks and are not counted) and reports them every 30
seconds and when it moves on. `stats::report` decides: a play counts after
half the song or 4 minutes (in a `mixes` library, 30 minutes or the end);
moving on by hand after 2 to 20 seconds is a skip; every listen of 2
seconds or more is kept in `plays`. Totals live in `user_tracks`, keyed by
person and track id, so they survive renames, moves and rescans.

## People

Everyone sees the whole library; what they do with it is their own.
`browse::from(user)` joins only that person's `user_tracks`, so the song
list, sorting by rating or plays, and smart playlists (which read their
owner's) see only theirs. A playlist is reached only by its owner: the
handlers answer 404 for anyone else's, and a smart rule can name only the
owner's playlists.

Routes that change the whole library carry a `need_*` layer: the inbox,
plans to add and naming templates need **add music**; scans and Library
health need **fix the library**; applying a plan checks its kind (trash
or add); people, backups, the network settings and waveform switches need
**admin**. An admin may do everything. The page hides what someone may
not use (`me.js`), but the server is what refuses.

## Listening

`serve::Listeners` holds every open port. Normally one: `AOEDE_ADDR`, with
the port replaced by `net.port` from the settings table if the page set
one. Changing the port opens the new one beside the old and counts the
connections that arrive on it; finishing (allowed only once one has)
saves `net.port` and closes the rest. Nothing is saved before that, so a
restart halfway goes back to the old port.

## Web UI

Plain ES modules in `web/js/`, no build step: `api.js` (fetch and small
helpers), `tracklist.js` (the song list), `libraries.js` (libraries and
scans page), `main.js` (state, sidebar, browser, albums, keys), `player.js` (queue,
now-playing bar, waveform, Media Session, queue panel), `info.js` (song
info window), `settings.js` and `tabs.js` (settings window). `look.js` is
a plain script loaded in `<head>`: it sets the palette's CSS variables and
the play bar's place before the page is drawn, so there is no flash. The page's
view (filters, sort, columns) is kept in `localStorage`.

## Security

- Everything under `/api` but `/health`, `/session`, `/login` and
  `/setup` needs a session cookie (`HttpOnly`, `SameSite=Strict`, `Secure`
  over HTTPS). The page itself is public; it holds nothing.
- Anything that changes something must carry `x-aoede` (another site's
  page cannot add a custom header without permission Aoede never gives)
  and, when the browser sends one, an `Origin` of this very host and port.
- A name and password per person, Argon2id. The first admin's first
  password, or a replacement, needs a setup code from `aoede setup-code`
  on the server, so nobody who merely reaches a fresh install can claim
  it. Changing a password ends that person's other sessions. A wrong name
  takes as long as a wrong password and is answered the same.
- Wrong passwords and setup codes are counted per address: five are free,
  then waits double from 30 s to an hour. Per address, not per account, so
  a stranger cannot lock you out.
- `AOEDE_ALLOW_FROM` limits who may connect; this machine always may.
- `AOEDE_HOSTS` blocks DNS rebinding.
- `X-Forwarded-For` is believed only from `AOEDE_TRUSTED_PROXIES`.
- The content security policy lets only Aoede's own files run, so text and
  pictures read from music files can never carry script.
- The systemd unit sandboxes the service: it may write only to its data
  folder.
