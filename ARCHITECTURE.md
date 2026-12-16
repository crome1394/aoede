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
| `api.rs` | JSON endpoints: health, libraries, scan (start, progress, stop) |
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

- `AOEDE_ALLOW_FROM` limits who may connect; this machine always may.
- `AOEDE_HOSTS` blocks DNS rebinding.
- `X-Forwarded-For` is believed only from `AOEDE_TRUSTED_PROXIES`.
- The content security policy lets only Aoede's own files run, so text and
  pictures read from music files can never carry script.
- The systemd unit sandboxes the service: it may write only to its data
  folder.
