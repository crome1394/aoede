# AGENTS.md

Guidance for AI coding agents (and people) working on Aoede. Read
[README.md](README.md), [docs/plan.md](docs/plan.md) for what is being
built and in what order, and [ARCHITECTURE.md](ARCHITECTURE.md) for how
it works inside. This file covers how to work on it.

## What this is

A self-hosted music library and player for the browser: a Rust (axum +
SQLite) binary with a plain-JavaScript UI embedded. It reads someone's
whole music collection, often the only copy they have of some of it, so
**never damaging a music file matters more than any feature**.

## Layout

- `src/` Rust server; one module per concern (table in ARCHITECTURE.md).
- `web/` UI: `index.html`, `app.css`, ES modules in `web/js/`. No build
  step, no bundler, no npm.
- `tests/server.rs` whole-router tests; `tests/scan.rs` scans files made
  with ffmpeg; `tests/e2e/` browser tests (deno + puppeteer-core + Chrome).
- `tools/` stand-alone helpers (`survey.py`: read-only damage and tag
  survey of a folder).
- `deploy/` systemd unit, settings template, install and push scripts.
- `docs/` user guides and the plan.

## Build, run, test

```sh
cargo build                          # debug build; reads web/ from disk
AOEDE_DATA=/tmp/aoede-dev AOEDE_ENV_FILE=/nonexistent ./target/debug/aoede
cargo test                           # unit tests and tests/server.rs
cargo clippy --all-targets           # pedantic lints are on; finish with none
tests/e2e/run.sh                     # browser tests on a throwaway server and made-up library
cargo build --release                # embeds web/ in the binary
```

- A **debug** build serves `web/` from disk: UI changes need only a browser
  refresh. A **release** build must be rebuilt.
- Use a throwaway `AOEDE_DATA` and a copy of some music, never anyone's
  real library. Set `AOEDE_ENV_FILE=/nonexistent` so a local
  `/etc/aoede.env` is not read.
- Before finishing: `cargo test`, `cargo clippy --all-targets` and
  `tests/e2e/run.sh` clean.
- A schema step must be tested on a database that already has data
  (`db::tests::upgrades_keep_existing_tracks`), not only on an empty one.
- Never run `cargo fmt`: the code is not rustfmt-formatted.
- One logical change per commit, so any one can be undone.

## What matters most

In this order. When they pull against each other, or against a feature,
the earlier one wins.

1. **The music files.** A file is never lost, overwritten, half-written or
   changed without a preview the owner approved.
2. **The owner's data.** Play counts, stars, ratings and playlists survive
   rescans, renames, moves and upgrades.
3. **Security.** Nobody plays or changes anything without signing in.
4. **Code quality.** Small, clear, tested, free of warnings.

A change that weakens any of these needs the owner's explicit agreement,
stated in the commit message.

## Rules

- Aoede only **reads** the library unless the owner approves a change
  plan. Scans, the damage check and playback must work on a read-only
  mount.
- Never delete a music file. Removal moves it to the library's
  `.aoede-trash/`.
- Writing a file: write to a temporary name in the same folder, fsync,
  check, then rename. Never write over an existing file.
- Nothing runs in the background unless the owner starts it (no timers,
  no scheduled scans).
- Every schema change is a new numbered step in `db::migrate`, in its own
  transaction; existing steps are never edited.
- Nothing about a particular installation (host names, addresses, paths
  on someone's NAS) goes into the repository. Examples use
  `example.com` and `192.0.2.x`.
- Keep the README short (see its layout); details go in `docs/`.
- Update CHANGELOG.md under *Unreleased* with each user-visible change.
