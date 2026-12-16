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
- `tools/survey.py`: a read-only check of a music folder for damaged files,
  with tags and audio details.
