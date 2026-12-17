# Aoede

<img src="docs/icon.svg" width="96" align="right" alt="">

A self-hosted music library and player for your browser, in the spirit of
iTunes. It plays the music you already have, keeps your folders tidy, and
never touches a file unless you ask it to.

[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-stable-orange?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Database: SQLite](https://img.shields.io/badge/database-SQLite-003B57?logo=sqlite&logoColor=white)](docs/plan.md)
[![Platform: Linux](https://img.shields.io/badge/platform-Linux-informational?logo=linux&logoColor=white)](docs/plan.md)
[![Self-hosted](https://img.shields.io/badge/self--hosted-yes-2ea44f)](docs/plan.md)
[![Status: early development](https://img.shields.io/badge/status-early%20development-BE185D)](docs/plan.md)

## Features (planned)

| | |
|---|---|
| **Browse** | Artist, album artist, album, genre, year, rating, play count, last played; compilations and multi-disc sets done right |
| **Search** | Instant, as you type, across a library of 150,000+ files |
| **Play** | In the browser, with gapless playback, volume levelling, media keys and a queue that survives a reload |
| **Live mixes** | Long recordings remember where you stopped; cue sheets and chapters become a track list |
| **Playlists** | Regular and smart playlists, with a rule editor you can drive from the keyboard |
| **Yours** | Stars, play counts and (optionally) ratings; nothing runs in the background unless you start it |
| **Add music** | Upload in the browser into an inbox; review where each file will go before anything moves |
| **Library health** | Duplicates, missing files, inconsistent tags and missing artwork, with fixes you approve |
| **Later** | Edit track details, look up tags and art on MusicBrainz, audiobooks |
| **Small** | One binary with the UI built in; runs in a 1 GB Proxmox LXC |

## Quick start

```sh
cargo build --release
AOEDE_DATA=./data ./target/release/aoede     # http://127.0.0.1:3050
```

For a real installation (Proxmox LXC, music on a NAS, systemd) see
[docs/deploy.md](docs/deploy.md).

## Documentation

| | |
|---|---|
| [docs/plan.md](docs/plan.md) | What will be built, how, and in what order |
| [docs/deploy.md](docs/deploy.md) | Install in a Proxmox LXC, music over NFS, file owners, settings, upgrades |
| [ARCHITECTURE.md](ARCHITECTURE.md) | How it works inside |
| [CHANGELOG.md](CHANGELOG.md) | What changed in each version |
| [AGENTS.md](AGENTS.md) | Rules for working on the code (people and AI agents) |

## Status

All ten steps of the [plan](docs/plan.md) are done: libraries are scanned, browsed,
searched and played, behind a password; everyone in the house can have
their own account and permissions; plays, ratings and loved songs
are kept; playlists and smart playlists organise them; long mixes show
their chapters and carry on where you stopped; music is added by upload,
through an inbox and a plan you approve; a health page finds damaged
files, duplicates and leftovers; songs play gaplessly and equally loud;
the database is backed up daily, your data exports as JSON, and playlists
download as a zip to copy to a phone.

## License

[MIT](LICENSE)
