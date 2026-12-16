# Changelog

All notable changes to Aoede. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- Project plan ([docs/plan.md](docs/plan.md)), README and icon.
- The server: settings from `/etc/aoede.env`, allowed addresses and host
  names, connection limits, security headers, a SQLite database with
  upgrades, and `/api/health`.
- A placeholder page showing that the server is running.
- Deployment: `deploy/push.sh`, `deploy/install.sh`, a sandboxed systemd
  service, and [docs/deploy.md](docs/deploy.md) (including file owners for
  music on NFS in a Proxmox LXC).
- Libraries: `aoede library add|list|skip|unskip`. A library is a music
  folder with a kind (music, mixes, audiobooks) and folders to leave out.
- Scanning, only when started (`aoede scan [--full]` or the buttons on the
  page): tags and audio details for MP3, FLAC, M4A, Ogg, Opus, WMA, WAV,
  AIFF and more, the folder's cover picture, and a fingerprint so a moved
  or renamed file keeps its identity. A quick scan looks only at folders
  that changed; a full scan checks every file. Removed files are kept as
  missing; a share that looks empty or unreachable is never taken as
  "everything was deleted". A stopped scan carries on where it left off.
- The page lists libraries with their tracks, hours, size, missing and
  unreadable files, and shows a scan's progress live.
- `tools/survey.py`: a read-only check of a music folder for damaged files,
  with tags and audio details.
