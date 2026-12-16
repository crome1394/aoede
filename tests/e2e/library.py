"""Made-up music for the browser tests.

    library.py <folder>                      a few short tones with tags and covers
    library.py --synthetic <db> <library> N  N tracks put straight into a library's
                                             database rows (no files), to try sizes
    library.py --sets <folder>               a mix with a cue sheet
"""
import random
import sqlite3
import struct
import subprocess
import sys
import zlib
from pathlib import Path


def png(w, h, rgb):
    raw = b"".join(b"\x00" + bytes(rgb) * w for _ in range(h))
    chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def tone(root, rel, hz, seconds, **tags):
    out = root / rel
    out.parent.mkdir(parents=True, exist_ok=True)
    cmd = ["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", f"sine=frequency={hz}:duration={seconds}"]
    for k, v in tags.items():
        cmd += ["-metadata", f"{k}={v}"]
    subprocess.run(cmd + [str(out)], check=True)


def music(root):
    root = Path(root)
    tone(root, "Hits/01.mp3", 300, 20, title="Say You, Say Me", artist="Lionel Richie", album="Hits of 1985 (Disc 1)", genre="Pop", date="1985", track="1")
    tone(root, "Hits/02.mp3", 350, 24, title="Crazy For You", artist="Madonna", album="Hits of 1985 (Disc 1)", genre="Pop", date="1985", track="2")
    tone(root, "Tron/CD1/01.mp3", 400, 10, title="Overture", artist="Daft Punk", album="TRON: Legacy (Disc 1)", genre="Soundtrack", date="2010", track="1")
    tone(root, "Tron/CD2/01.mp3", 450, 15, title="Derezzed", artist="Daft Punk", album="TRON: Legacy (Disc 2)", genre="Soundtrack", date="2010", track="1", disc="2")
    tone(root, "Long/01.mp3", 550, 5, title="A song with a title long enough to need cutting off in every column it appears in",
         artist="An Artist Whose Name Goes On And On Past Any Column Width", album="An Album Name So Long That No Column Could Ever Hold All Of It (Special Deluxe Remastered Edition)", genre="Soundtrack")
    # WMA: browsers cannot play it, so the server converts it as it streams.
    tone(root, "Old/01.wma", 520, 90, title="Converted Tune", artist="Old Rips", album="Old Rips", genre="Rock", track="1")
    tone(root, "Mixes/DJ Scorch - The best of Forever Hardcore part 1.mp3", 500, 60)
    # No tags and no "Artist - Title" in the name: the artist stays unknown.
    tone(root, "Mixes/Untitled.Warehouse.Session.mp3", 480, 8)
    (root / "Tron/CD1/cover.png").write_bytes(png(300, 300, (30, 60, 160)))
    (root / "Hits/folder.png").write_bytes(png(300, 300, (190, 24, 93)))


def sets(root):
    """A two-minute mix with a cue sheet: three chapters (a mixes library)."""
    root = Path(root)
    tone(root, "DJ Test - Sunrise set.mp3", 330, 120, title="Sunrise set", artist="DJ Test")
    (root / "DJ Test - Sunrise set.cue").write_bytes(
        b'PERFORMER "DJ Test"\nTITLE "Sunrise set"\nFILE "DJ Test - Sunrise set.mp3" MP3\n'
        b'  TRACK 01 AUDIO\n    TITLE "Warm up"\n    INDEX 01 00:00:00\n'
        b'  TRACK 02 AUDIO\n    TITLE "Peak"\n    PERFORMER "Guest"\n    INDEX 01 00:40:00\n'
        b'  TRACK 03 AUDIO\n    TITLE "Cool down"\n    INDEX 01 01:20:00\n')


def uploads(root):
    """Files to upload through the page: one new song, and a copy of one
    already in the Music library."""
    root = Path(root)
    tone(root, "Upload Artist - New Song.mp3", 610, 6, title="New Song", artist="Upload Artist", album="Fresh", date="2020", track="1")
    # Damaged in the middle, for the health page's damage check.
    tone(root, "broken.mp3", 640, 30, title="Broken", artist="Upload Artist", album="Fresh", date="2020", track="2")
    data = bytearray((root / "broken.mp3").read_bytes())
    data[200000:212000] = b"\xff" * 4000 + bytes(range(256)) * 31 + bytes(64)
    (root / "broken.mp3").write_bytes(bytes(data))


def synthetic(db_path, library, count):
    db = sqlite3.connect(db_path)
    lib = db.execute("SELECT id FROM libraries WHERE name = ?", (library,)).fetchone()[0]
    rnd = random.Random(1)
    artists = [f"Artist {i:04d}" for i in range(3000)]
    genres = ["Rock", "Pop", "Electronic", "Hardcore", "Soundtrack", "Jazz", "Classical", "Hip-Hop", "Trance", None]
    rows = []
    for i in range(count):
        a = rnd.choice(artists)
        al = f"Album {rnd.randint(1, 4)} of {a}"
        rows.append((lib, f"x/{i}.mp3", "x", 1000 + i, 1, f"f{i}", rnd.randint(120000, 420000), f"Song {i}", a, a, al,
                     rnd.randint(1, 14), rnd.randint(1990, 2025), rnd.choice(genres), a, al, a.lower(), al.lower(), f"song {i}"))
    db.executemany(
        """INSERT INTO tracks (library_id, path, folder, size, mtime, fingerprint, status, format, bitrate, has_art,
               duration_ms, title, artist, album_artist, album, track_no, year, genre, group_artist, group_album,
               artist_key, album_key, title_key, added, updated)
           VALUES (?, ?, ?, ?, ?, ?, 'ok', 'mpeg', 320, 0, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1797000000, 1797000000)""",
        rows)
    db.commit()


if __name__ == "__main__":
    if sys.argv[1] == "--synthetic":
        synthetic(sys.argv[2], sys.argv[3], int(sys.argv[4]))
    elif sys.argv[1] == "--sets":
        sets(sys.argv[2])
    elif sys.argv[1] == "--uploads":
        uploads(sys.argv[2])
    else:
        music(sys.argv[1])
