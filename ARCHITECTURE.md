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
- **Empty share.** If the library folder cannot be opened, or is empty while
  tracks were known, the scan stops and changes nothing.

## Security

- `AOEDE_ALLOW_FROM` limits who may connect; this machine always may.
- `AOEDE_HOSTS` blocks DNS rebinding.
- `X-Forwarded-For` is believed only from `AOEDE_TRUSTED_PROXIES`.
- The content security policy lets only Aoede's own files run, so text and
  pictures read from music files can never carry script.
- The systemd unit sandboxes the service: it may write only to its data
  folder.
