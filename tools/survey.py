#!/usr/bin/env python3
"""Read-only survey of a music folder: tags, audio details and damage.

    survey.py <folder> <report.tsv>

Every audio file is decoded in full with ffmpeg (errors are recorded, with
the time where they start); FLAC files are also checked against their
built-in MD5 with `flac -t`. Nothing in <folder> is written to.
Needs ffmpeg (ffprobe) and flac.
"""
import csv
import json
import os
import subprocess
import sys

AUDIO = {".mp3", ".flac", ".m4a", ".mp4", ".aac", ".ogg", ".opus", ".wma", ".wav", ".aif", ".aiff", ".ape", ".wv"}
TAGS = ["title", "artist", "album_artist", "album", "track", "disc", "date", "genre", "compilation"]


def probe(path):
    r = subprocess.run(["ffprobe", "-v", "error", "-print_format", "json", "-show_format", "-show_streams", path],
                       capture_output=True, text=True)
    if r.returncode != 0:
        return None, r.stderr.strip().splitlines()[:1]
    return json.loads(r.stdout), []


def decode_errors(path, before_end=None):
    """Decode the whole file (or only its last seconds); return (error count, first error line)."""
    start = ["-sseof", str(-before_end)] if before_end else []
    r = subprocess.run(["ffmpeg", "-nostdin", "-v", "error", *start, "-i", path, "-map", "0:a:0", "-f", "null", "-"],
                       capture_output=True, text=True)
    lines = [l for l in r.stderr.splitlines() if l.strip()]
    return len(lines) + (1 if r.returncode != 0 and not lines else 0), (lines[0] if lines else "")


def has_id3v1_tail(path):
    """An MP3-style tag stuck on the end of a file (old taggers did this to FLACs)."""
    with open(path, "rb") as f:
        f.seek(-128, os.SEEK_END)
        return f.read(3) == b"TAG"


def flac_md5(path):
    r = subprocess.run(["flac", "-t", "-s", path], capture_output=True, text=True)
    return "ok" if r.returncode == 0 else (r.stderr.strip().splitlines() or ["failed"])[-1]


def main():
    root, out = sys.argv[1], sys.argv[2]
    rows = []
    for dirpath, dirs, files in os.walk(root):
        dirs.sort()
        for name in sorted(files):
            path = os.path.join(dirpath, name)
            rel = os.path.relpath(path, root)
            ext = os.path.splitext(name)[1].lower()
            row = {"path": rel, "ext": ext, "size": os.path.getsize(path)}
            if ext not in AUDIO:
                row["status"] = "not audio"
                rows.append(row)
                continue
            info, err = probe(path)
            if info is None:
                row.update(status="unreadable", problem=err[0] if err else "")
                rows.append(row)
                continue
            fmt = info.get("format", {})
            audio = next((s for s in info.get("streams", []) if s.get("codec_type") == "audio"), {})
            tags = {k.lower(): v for k, v in fmt.get("tags", {}).items()}
            tags.update({k.lower(): v for k, v in audio.get("tags", {}).items() if k.lower() not in tags})
            row.update(codec=audio.get("codec_name", ""), seconds=round(float(fmt.get("duration", 0) or 0)),
                       kbps=round(int(fmt.get("bit_rate", 0) or 0) / 1000), rate=audio.get("sample_rate", ""),
                       art=any(s.get("disposition", {}).get("attached_pic") for s in info.get("streams", [])))
            for t in TAGS:
                row[t] = tags.get(t, tags.get(t.replace("_", " "), tags.get("albumartist" if t == "album_artist" else t, "")))
            n, first = decode_errors(path)
            row["errors"] = n
            row["problem"] = first
            if ext == ".flac":
                row["flac_md5"] = flac_md5(path)
            bad = n > 0 or row.get("flac_md5", "ok") != "ok" or row["size"] == 0
            if bad and row["size"] > 0 and n > 0 and decode_errors(path, 2)[0] == n:
                # Every error is in the last two seconds: a cut-off final frame or bytes
                # after the audio (an ID3v1 tag on a FLAC). Nothing you can hear.
                if ext != ".flac" or has_id3v1_tail(path):
                    bad = False
                    row["problem"] = "harmless: " + ("ID3v1 tag after the audio" if ext == ".flac" else "junk in the last 2 s") \
                        + " | " + first
            row["status"] = "damaged" if bad else ("ok" if n == 0 and row.get("flac_md5", "ok") == "ok" else "ok, odd ending")
            rows.append(row)
            print(f'{row["status"]:15} {rel}', flush=True)
    cols = ["status", "path", "ext", "size", "codec", "kbps", "rate", "seconds", "art", *TAGS, "errors", "flac_md5", "problem"]
    with open(out, "w", newline="") as f:
        w = csv.DictWriter(f, cols, delimiter="\t", extrasaction="ignore")
        w.writeheader()
        w.writerows(rows)


if __name__ == "__main__":
    main()
