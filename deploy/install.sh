#!/usr/bin/env bash
# Installs or upgrades Aoede on a Debian/Ubuntu machine (e.g. a Proxmox LXC).
# Run as root from a folder containing the `aoede` binary and this `deploy/`
# folder:   ./deploy/install.sh ./aoede
set -euo pipefail

BIN="${1:-./aoede}"
HERE="$(cd "$(dirname "$0")" && pwd)"

if [[ $EUID -ne 0 ]]; then echo "Run as root." >&2; exit 1; fi
if [[ ! -x "$BIN" ]]; then echo "Binary not found: $BIN" >&2; exit 1; fi
if ! "$BIN" --version >/dev/null; then
  echo "The binary does not run on this machine (see the message above)." >&2
  exit 1
fi

# The service user may already exist with a chosen ID (one mapped through
# to the NAS that holds the music, see docs/deploy.md): keep it as it is.
id aoede &>/dev/null || useradd --system --home /var/lib/aoede --shell /usr/sbin/nologin aoede
install -d -o aoede -g "$(id -gn aoede)" -m 700 /var/lib/aoede

if [[ ! -f /etc/aoede.env ]]; then
  install -m 640 -o root -g "$(id -gn aoede)" "$HERE/aoede.env.example" /etc/aoede.env
fi

# ffmpeg reads tags, checks files and converts formats the browser can't
# play; flac checks FLAC files against their built-in checksum.
if ! command -v ffmpeg >/dev/null || ! command -v flac >/dev/null; then
  apt-get update -qq && apt-get install -y -qq --no-install-recommends ffmpeg flac >/dev/null
fi

# Staged beside the installed binary first, then swapped in one step.
install -m 755 "$BIN" /usr/local/bin/aoede.new

# Before an upgrade, keep a copy of the database as it was: a new version
# may upgrade it on start. The service is stopped first. The new binary
# makes the copy (`aoede backup --before-upgrade` does not upgrade the
# database, and checks the copy); if it cannot, the files are copied as
# they are, the database with its write-ahead log. The last five are kept.
if [[ -f /var/lib/aoede/aoede.db ]]; then
  BACKUPS=/var/lib/aoede/backups
  install -d -o aoede -g "$(id -gn aoede)" -m 700 "$BACKUPS"
  systemctl stop aoede 2>/dev/null || true
  if made="$(runuser -u aoede -- env AOEDE_ENV_FILE=/etc/aoede.env /usr/local/bin/aoede.new backup --before-upgrade 2>&1)"; then
    echo "Database copied to ${made#Backed up to }"
  else
    echo "aoede backup failed ($made); copying the files instead" >&2
    STAMP="$(date +%Y-%m-%d-%H%M%S)"
    for f in /var/lib/aoede/aoede.db /var/lib/aoede/aoede.db-wal; do
      [[ -f "$f" ]] && cp -p "$f" "$BACKUPS/before-upgrade-$STAMP.$(basename "$f" | sed 's/^aoede\.//')"
    done
    echo "Database copied to $BACKUPS/before-upgrade-$STAMP.db"
  fi
  # (With none left, ls fails: that must not stop the upgrade halfway.)
  { ls -1t "$BACKUPS"/before-upgrade-*.db 2>/dev/null || true; } | tail -n +6 | while read -r old; do rm -f "$old" "${old%.db}.db-wal" "${old%.db}.db-shm"; done
fi

mv -f /usr/local/bin/aoede.new /usr/local/bin/aoede
install -m 644 "$HERE/aoede.service" /etc/systemd/system/aoede.service
systemctl daemon-reload
systemctl enable aoede >/dev/null
systemctl restart aoede

# Wait for the new process to answer. It upgrades the database before it
# starts listening, so a healthy answer means the upgrade went through.
ADDR="$(sed -n 's/^[[:space:]]*AOEDE_ADDR=//p' /etc/aoede.env | tail -n 1 | tr -d '"'"'"' ')"
ADDR="${ADDR:-127.0.0.1:3050}"
PORT="${ADDR##*:}"
URL="http://127.0.0.1:$PORT/api/health"
HEALTH=""
for _ in $(seq 40); do
  if HEALTH="$(curl -sf --max-time 5 "$URL")"; then break; fi
  HEALTH=""
  systemctl is-failed --quiet aoede && break
  sleep 0.5
done
if [[ -z "$HEALTH" ]]; then
  systemctl --no-pager --lines=15 status aoede || true
  echo "Aoede did not report healthy at $URL. See: journalctl -u aoede -n 50" >&2
  exit 1
fi
echo "Aoede is running: $HEALTH"
echo "Data: /var/lib/aoede   Settings: /etc/aoede.env"
