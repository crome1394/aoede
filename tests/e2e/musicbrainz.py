"""A stand-in for MusicBrainz's web service, for the browser tests: any
search finds the "Hits of 1985" compilation of tests/e2e/library.py, and
a release with a track too many."""

import json
import time
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import unquote

VARIOUS = [{"name": "Various Artists", "joinphrase": "", "artist": {"id": "89ad4ac3-39f7-470e-963a-56509c546377"}}]
RIGHT = "11111111-1985-4000-8000-000000000001"
WRONG = "11111111-1985-4000-8000-000000000002"


def track(n, title, artist, artist_id, ms):
    credit = [{"name": artist, "joinphrase": "", "artist": {"id": artist_id}}]
    return {"id": f"22222222-1985-4000-8000-00000000000{n}", "position": n, "title": title, "length": ms,
            "recording": {"id": f"33333333-1985-4000-8000-00000000000{n}"}, "artist-credit": credit}


TRACKS = [
    track(1, "Say You, Say Me", "Lionel Richie", "44444444-1985-4000-8000-000000000001", 20000),
    track(2, "Crazy for You", "Madonna", "44444444-1985-4000-8000-000000000002", 24000),
]
RELEASES = {
    RIGHT: {"id": RIGHT, "title": "Hits of 1985", "date": "1985-11-01", "country": "GB", "artist-credit": VARIOUS,
            "release-group": {"first-release-date": "1985-11-01", "genres": [{"name": "pop", "count": 4}, {"name": "synth-pop", "count": 2}]}, "label-info": [{"label": {"name": "Test Records"}}],
            "media": [{"position": 1, "format": "Vinyl", "tracks": TRACKS}]},
    WRONG: {"id": WRONG, "title": "Hits of 1985 (Deluxe)", "date": "2005", "country": "US", "artist-credit": VARIOUS,
            "release-group": {"first-release-date": "1985-11-01"},
            "media": [{"position": 1, "format": "CD", "tracks": TRACKS + [track(3, "Bonus", "Madonna", "44444444-1985-4000-8000-000000000002", 30000)]}]},
}


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        path = self.path.split("?", 1)[0].rstrip("/")
        if path == "/ws/2/release":
            # Slow, as the real one often is, so the page's "Searching…" shows.
            time.sleep(1.5)
            body = {"releases": [{"id": WRONG, "score": 100, "track-count": 3}, {"id": RIGHT, "score": 95, "track-count": 2}]}
        elif path == "/ws/2/recording":
            # A song's title, by the artist: on both releases.
            asked = unquote(self.path)
            on = [{"id": RIGHT, "track-count": 2}, {"id": WRONG, "track-count": 3}]
            body = {"recordings": [{"title": t["title"], "releases": on} for t in TRACKS if f'"{t["title"]}"' in asked]}
        elif path.startswith("/ws/2/release/") and path.rsplit("/", 1)[1] in RELEASES:
            body = RELEASES[path.rsplit("/", 1)[1]]
        else:
            self.send_error(404)
            return
        data = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


HTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
