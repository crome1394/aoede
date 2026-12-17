#!/usr/bin/env bash
# Browser tests: starts a throwaway Aoede on 127.0.0.1:3951 with a temporary
# data folder and a made-up library (a few tones made with ffmpeg, plus
# 150,000 tracks put straight into the database to try the list at size),
# runs flows.ts, stops the server. Never touches real music.
#
#   tests/e2e/run.sh
#
# Needs deno, ffmpeg, python3 and Chrome (CHROME=/path/to/chrome if it isn't
# /usr/bin/google-chrome-stable). Screenshots and the server log land in the
# temporary folder printed at the end.
set -euo pipefail
cd "$(dirname "$0")/../.."

PORT=3951
MBPORT=3961 # the stand-in MusicBrainz (3952 is the port-change test's)
for p in $PORT $MBPORT; do
  if ss -ltn | grep -q ":$p "; then
    echo "Port $p is already in use; stop that server first." >&2
    exit 1
  fi
done
cargo build -q
DIR="$(mktemp -d -t aoede-e2e-XXXXXX)"
export AOEDE_DATA="$DIR/data" AOEDE_ADDR="127.0.0.1:$PORT" AOEDE_ENV_FILE=/nonexistent
export AOEDE_MUSICBRAINZ_URL="http://127.0.0.1:$MBPORT/ws/2"
BIN="$PWD/target/debug/aoede"
URL="http://127.0.0.1:$PORT"

stop() {
  local pid p
  for p in $PORT $MBPORT; do
    pid="$(ss -ltnp 2>/dev/null | grep ":$p " | grep -o 'pid=[0-9]*' | cut -d= -f2 || true)"
    if [[ -n "$pid" ]]; then kill "$pid" || true; fi
  done
}
trap stop EXIT

python3 tests/e2e/library.py "$DIR/music"
python3 tests/e2e/library.py --sets "$DIR/sets"
python3 tests/e2e/library.py --uploads "$DIR/uploads"
cp "$DIR/music/Tron/CD1/01.mp3" "$DIR/uploads/copy of Overture.mp3"
# Not music: listed by the health page.
printf 'x' > "$DIR/music/Hits/Thumbs.db"
mkdir -p "$DIR/big" "$DIR/extra"
"$BIN" library add Music "$DIR/music" >/dev/null
"$BIN" library add Big "$DIR/big" >/dev/null
"$BIN" library add Sets "$DIR/sets" --kind mixes >/dev/null
"$BIN" scan >/dev/null
python3 tests/e2e/library.py --synthetic "$AOEDE_DATA/aoede.db" Big 150000
# A library Aoede may not write to, for the inbox's warning.
chmod 555 "$DIR/sets"
# No password yet: the page sets one with this, as a person would.
AOEDE_SETUP_CODE="$("$BIN" setup-code | sed -n 's/^Setup code: //p')"
export AOEDE_SETUP_CODE

(nohup python3 tests/e2e/musicbrainz.py "$MBPORT" >"$DIR/musicbrainz.log" 2>&1 &)
(nohup "$BIN" >"$DIR/server.log" 2>&1 &)
for _ in $(seq 40); do
  curl -sf "$URL/api/health" >/dev/null && break
  sleep 0.25
done

status=0
AOEDE_URL="$URL" deno run -A tests/e2e/flows.ts "$DIR" || status=$?
AOEDE_URL="$URL" deno run -A tests/e2e/phone.ts "$DIR" || status=$?
AOEDE_URL="$URL" deno run -A tests/e2e/scroll.ts "$DIR" || status=$?
chmod 755 "$DIR/sets"
echo "Screenshots and server log: $DIR"
exit $status
