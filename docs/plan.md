# Aoede plan

What Aoede will be, how it will work, and the order it gets built in.
This is a working document: change it as decisions are made.

## Goals

- Play the music you already own (CD rips and long live-recorded mixes)
  from any browser on your network.
- Feel like iTunes at its best: a fast library you browse with the
  keyboard, a column browser, ratings, smart playlists.
- Avoid what iTunes got wrong: **library hygiene and file-storage
  hygiene**. The folders on disk are the truth. Aoede never moves, renames,
  re-tags or deletes a file unless you ask, and it always shows a preview
  first.
- Stay small: one binary, one SQLite file, about 1 GB of RAM, and no
  work in the background unless you start it.
- One person uses it. Sign-in stays, because the code may be published
  and run by others, but there are no roles or shared accounts.

## Not goals

- Ripping CDs, DRM, buying music, video.
- Podcasts (Themisto covers them).
- Downloading music automatically (Lidarr and the like).
- Importing an iTunes library.
- Editing audio.

## What matters most

The same order as Davit. When they pull against each other, the earlier
one wins.

1. **Your files.** A file is never lost, overwritten, half-written or
   changed without a preview and a yes.
2. **Your data.** Ratings, play counts and playlists survive rescans,
   renames, moves and upgrades.
3. **Security.** Nobody plays or changes anything without signing in.
4. **Code quality.** Small, clear, tested, no warnings.

## Target system

| | |
|---|---|
| Container | Proxmox LXC, Debian 13, unprivileged |
| Resources | 1–2 vCPU, 1 GB RAM, 16 GB disk (database and artwork cache) |
| Music | NFS share from the NAS, mounted on the Proxmox host and bind-mounted into the LXC, read-write |
| Access | LAN and Tailscale, HTTPS through a reverse proxy (Caddy) |
| Size it must handle | 930 GB, ~154,000 files, ~10,400 folders, and growing |

**User IDs in an unprivileged LXC.** Proxmox shifts every user ID in an
unprivileged container by 100000 on the host (UID 1000 inside is 101000
outside), and NFS stores whatever ID the host sends. So files Aoede writes
would land on the NAS as 101000, not as the owner of the rest of the
music. The fix is to map the one service user straight through with
`lxc.idmap` (container 1000:100 → host 1000:100, or whoever owns the
music), so new files get the same owner as the old ones. `docs/deploy.md`
will give the exact lines. Aoede checks at start-up and says plainly if
the library is read-only or if new files would get the wrong owner.

## Stack

Same conventions as Davit and Blockseq.

| Part | Choice | Why |
|---|---|---|
| Server | Rust, axum, tokio | Same as Davit and Blockseq; small and fast |
| Database | SQLite (rusqlite, bundled) with FTS5, WAL mode | One file; full-text search built in |
| Tags | `lofty` crate | Reads and writes ID3v2, Vorbis comments, MP4, APE; FLAC, MP3, M4A/ALAC, Opus, Ogg, WAV, AIFF |
| Transcoding | `ffmpeg` (Debian package) run as a subprocess | Handles every format; nothing to link against |
| Audio analysis | `ffmpeg` (ebur128) | ReplayGain values for files that have none |
| UI | Plain HTML, CSS and ES modules in `web/`, embedded in release builds | No npm, no bundler; same as Davit |
| Passwords | Argon2id | Same as Davit |
| Deploy | `deploy/push.sh <host>`: build on the workstation, copy the binary, systemd unit | Same as Davit |

## How it works

### The library on disk

- A **library** is a named root folder (for example *Music* and
  *Audiobooks*) with a kind (`music`, `mixes` or `audiobooks`) that sets
  defaults such as shuffle and resume.
- Aoede reads the folder layout as it is; your existing structure does
  not have to change.
- Writing to the library happens only through a **change plan**: a list of
  copy, move, rename and tag edits, shown to you, applied one file at a
  time, checked after each step and logged. A failed step stops the plan
  and leaves every file whole.
- Files are never deleted. "Remove" moves a file to a trash folder inside
  the library (`.aoede-trash/`), which you empty yourself.

### Stable track identity

Ratings and play counts must stay with a song when its file is renamed or
moved. Each track gets its own ID in the database, not tied to a path.
When a scan finds a file gone and a new file appears, they are matched by,
in order:

1. a MusicBrainz recording ID with the same duration;
2. a fingerprint of the audio: size plus a hash of a block from the start
   and from the end of the audio, which skips the tags;
3. tags plus duration, offered to you as a suggestion rather than applied.

Unmatched files that have disappeared are kept as *missing* for 30 days
(their ratings with them) before they are forgotten.

### Scanning

Scans run only when you start them (a button, or `aoede scan`). The
library rarely changes outside Aoede, so nothing runs on a timer.

| Scan | What it does |
|---|---|
| **First scan** | Reads every file's tags. Resumable, throttled, and the library fills in while it runs. Expect 30–90 minutes over the network. |
| **Quick scan** | Walks folders and re-reads only those whose modified time changed (files added, removed or renamed). A few minutes. |
| **Full scan** | Checks the size and modified time of every file, catching tag edits made by other programs. |
| **One folder** | Either scan for a single folder, from its page |
| **Uploads** | Files added through Aoede are indexed as they land; no scan needed. |

A library can list folders to skip (an audiobook folder inside the music
share, for example).

If the library folder is unreachable (NAS asleep, mount gone), the scan
stops and nothing is marked missing.

### What is stored

The main tables, so the later Subsonic API fits without changes:

| Table | Holds |
|---|---|
| `libraries` | Roots, kinds, folders to skip |
| `files` | Path, size, modified time, format, bitrate, sample rate, audio fingerprint |
| `tracks` | Stable ID, tags (title, artists, album, disc/track, year, genre, composer, sort tags, MusicBrainz IDs), duration, ReplayGain, link to the file |
| `albums`, `artists` | Grouped from tags; album artist decides grouping so compilations stay together |
| `chapters` | From `.cue` files and embedded chapters: start, end, title, performer |
| `artwork` | Embedded or folder images, with cached thumbnails on local disk |
| `user_tracks` | Rating, star, play count, skip count, last played, resume position (keyed by track; a user column can be added if more people ever use it) |
| `plays` | Every listen (track, time, how much was heard), for history and later scrobbling |
| `playlists`, `playlist_items` | Ordered tracks; folders of playlists |
| `smart_playlists` | Rules as JSON, limit, sort, live or snapshot |
| `inbox`, `change_plans`, `change_log` | Uploads waiting for review, planned file changes, everything Aoede ever did to a file |
| `sessions`, `activity` | Sign-ins and the activity log (planned for one person; schema 11 later added `users`, see ARCHITECTURE.md) |
| `tracks_fts` | Full-text search over titles, artists, albums, composers |

A play counts after half the track or 4 minutes, whichever is first.
For mixes it counts after 30 minutes or the end.

### Adding music (uploads and the inbox)

1. Drop files or folders on the page (or use the upload button). They go to
   an inbox on local disk, not into the library.
2. Aoede reads their tags, looks for duplicates already in the library, and
   proposes where each file goes using a naming template for that library:
   - Music: `{albumartist}/{year} - {album}/{disc}-{track:02} {title}.{ext}`
   - Mixes: `{artist}/{date} - {title}.{ext}`
3. You review the list, edit tags or paths, pick a library, and approve.
4. Files are copied into place, checked byte for byte, indexed, and only
   then removed from the inbox. An existing file is never overwritten.

Templates can be changed per library. Aoede never reorganises files
already in the library unless you ask for it as a change plan.

### Library health

A page listing problems, each with a suggested fix that you approve:

- **Damaged files.** The library has survived drive failures, so this
  comes first. An integrity check (on demand) decodes every file in full
  with ffmpeg, and uses the built-in MD5 for FLAC. It reports empty,
  truncated and corrupt files and where in the track the damage starts.
  Damaged files are flagged, never hidden, moved or deleted, and still
  play up to the damage.
- Duplicates (same audio fingerprint, or same tags and duration). When
  one copy is damaged, the healthy one is marked as the copy to keep.
- Missing files, and files that cannot be read
- Leftovers that are not music (`desktop.ini`, `Thumbs.db`, zipped
  albums), listed so you can decide
- Albums split by mismatched album-artist, year or disc tags
- Tracks without artwork, track numbers or album artist
- Inconsistent spellings ("Beatles" and "The Beatles")
- Files not matching the library's naming template (report only, never
  automatic)

### Lookups and editing (after 0.1)

- Edit a track's or album's details by hand to fill in what is missing
  (done: written into the files through a plan, with the originals kept
  in the trash and an undo).
- Tags from **MusicBrainz** and cover art from the **Cover Art Archive**,
  per album or per track, shown side by side with what you have.
- Requests are limited to one a second (MusicBrainz's rule) and cached.
- Changes are applied to Aoede's database by default. Writing them into
  the files is a separate, explicit step through a change plan.

### Playback

| Need | How |
|---|---|
| Any format in any browser | Files the browser can play are sent as they are; others (ALAC, WMA, …) are converted with ffmpeg on the fly |
| Away from home | Optional lower bitrate (Opus) per device |
| Seeking in 2-hour mixes | HTTP range requests on original files; for converted streams, ffmpeg starts at the requested time |
| Gapless | The next track is loaded and decoded ahead of time and joined in Web Audio |
| Volume levelling | ReplayGain track or album gain, from tags or Aoede's own analysis |
| Media keys, lock screen | Media Session API |
| Resume | Mixes and audiobooks start where you stopped, on any device |
| Cue sheets | One long file shows as a list of tracks you can skip between |
| Queue | Kept on the server, so a reload or another browser picks it up |

### Smart playlists

- Rules on any field: text (is, contains, starts with), numbers and dates
  (is, between, in the last *n* days), rating, starred, play count, library,
  format, bitrate, length.
- Groups of rules combined with *all* or *any*, nested.
- Limit by number of tracks, total time or size, chosen by most played,
  least recently played, random, highest rated, and so on.
- Live (updates as the library changes) or a snapshot.
- Built-in starters: *Recently added*, *Recently played*, *Top 25 most
  played*, *Never played*, *Loved*, *Five stars*, *Mixes* and
  *Unfinished* (songs of Mixes stopped part way); Settings → Playlists
  shows, hides, edits or resets them.
- The rule editor works with the keyboard alone.

### The interface

- **Sidebar:** libraries, smart playlists, playlists (in folders), inbox,
  library health.
- **Column browser** (Genre → Artist → Album) above the track list,
  toggled like iTunes.
- **Track list:** draws only the rows on screen, so 150,000 rows scroll
  smoothly; choose and order columns; sort by any column.
- **Album view:** an artwork grid.
- **Now playing bar:** artwork, progress with chapter marks, queue, volume.
- **Keyboard:** `/` search, `Space` play/pause, `←`/`→` seek,
  `Shift+←`/`→` previous/next, `J`/`K` move in the list, `Enter` play,
  `1`–`5` rate, `0` clear rating, `S` star, `Q` add to queue, `P` add to
  playlist, `?` list all shortcuts.
- Light and dark themes; works on a phone browser.

### Security

- One account, Argon2id password.
- Sign-in rate limiting, an activity log, sessions you can sign out
  remotely.
- Meant to sit behind a reverse proxy on a LAN or Tailscale; the code
  must still be safe if someone exposes it.

### Backups

- **Export** ratings, play counts and playlists as JSON.
- A database backup before every upgrade and on demand.

## Order of work

Each step is usable on its own and ends with tests and a commit.

| # | Step | You can then |
|---|---|---|
| 0 | Skeleton: axum, SQLite, migrations, config, systemd, `push.sh`, `docs/deploy.md`, AGENTS.md, ARCHITECTURE.md | Deploy an empty Aoede to the LXC |
| 1 | Scanner: first, quick and full scans, tags, artwork, track identity | See the whole library indexed, check the scan time |
| 2 | Browse and search: track list, column browser, albums, search | Find anything quickly |
| 3 | Playback: streaming, transcoding, queue, Media Session | Listen |
| 4 | Sign-in, play counts, stars; ratings (nice to have) | Keep it private, see what you play |
| 5 | Playlists, then smart playlists | Organise |
| 6 | Mixes: chapters and cue sheets, resume, play rules | Enjoy long sets |
| 7 | Uploads, inbox, change plans | Add music through Aoede |
| 8 | Library health | Clean up |
| 9 | Gapless, ReplayGain analysis | Polished playback |
| 10 | Export, backups | **Release 0.1** |

**Later:** lookups (MusicBrainz, Cover Art
Archive), audiobook libraries with speed control, OpenSubsonic API (phone and desktop apps), an Aoede Android app,
scrobbling to ListenBrainz or Last.fm, lyrics (embedded and `.lrc`),
`/metrics` for Prometheus.

## Decisions

| | |
|---|---|
| Users | One person |
| Music share | NFS, writable; new files must keep the existing owner (see *Target system*) |
| Scanning | Manual only |
| Ratings | Nice to have, not required |
| Editing tags | Done after 0.1: written into the files through a checked plan |
| Audiobooks | After 0.1; skipped by the music library until then |
| iTunes import | Not needed |

## Open questions

- Which folders become which library (music, mixes), and which are
  skipped?
- Is there a folder of music waiting to be sorted that the inbox should
  pick up?
