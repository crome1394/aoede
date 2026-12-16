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
| `api.rs` | JSON endpoints (`/api/health` so far) |
| `web.rs` | Serves `web/`: from disk in debug builds, embedded in release builds |

## Data

- `AOEDE_DATA` (default `/var/lib/aoede`) holds `aoede.db` (SQLite, WAL)
  and `aoede.lock`. Music is never stored there.
- The schema version is `PRAGMA user_version`; `db::migrate` applies each
  missing step in its own transaction. A newer database is refused.
- A second server on the same data folder is refused (`aoede.lock`).

## Security

- `AOEDE_ALLOW_FROM` limits who may connect; this machine always may.
- `AOEDE_HOSTS` blocks DNS rebinding.
- `X-Forwarded-For` is believed only from `AOEDE_TRUSTED_PROXIES`.
- The content security policy lets only Aoede's own files run, so text and
  pictures read from music files can never carry script.
- The systemd unit sandboxes the service: it may write only to its data
  folder.
