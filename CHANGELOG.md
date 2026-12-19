# Changelog

All notable changes to Aoede. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- People: everyone in the house can have their own account (Settings →
  Users, for admins; or `aoede user add <name>` on the server). Each has
  their own playlists, ratings, loved songs, play counts, places in mixes
  and queue, and sees the whole library.
- Permissions per person: **Add music** (the inbox, naming), **Fix the
  library** (scans, Library health: damage, duplicates, the trash) and
  **Admin** (all of that, plus people, backups and the server's port).
  Someone with none of them listens and keeps their own playlists; the
  server refuses them anything that changes the whole library, and the
  page does not show it.
- An admin can rename someone, set a new password for them (which signs
  them out) or remove them with their playlists and plays. The last admin
  cannot be removed or demoted.
- `aoede user list`, `aoede password <name>`; `AOEDE_USER=<name>` makes
  the playlist, export and import commands act for that person.
- Libraries from the page (admins): Libraries & scans → Add a library…,
  choosing the folder on the server; Change… renames one, points it at
  another folder (the next scan finds its songs there, keeping their plays
  and playlist places) or leaves folders out of scans; Remove… takes it out
  of Aoede without touching the files. Also `aoede library move`,
  `rename` and `remove`.
- Editing song details (for those who may fix the library): a song's info
  → Edit details…, for the song or, ticking *Apply my changes to all N
  songs*, every song of its album (all fields but title, track and disc). Shown as a
  plan first; each file gets its new tags in a copy that replaces it only
  once its audio is checked to be identical and the tags read back. The
  originals are kept in the library's `.aoede-trash` (Settings → Editing
  switches that off), and Undo writes the old details back. A field the
  file has no tag for starts with the name guessed from the file name,
  marked, so saving writes it in.
  MP3s are checked byte for byte between their tags; old rips with a cut
  short last frame, padding before the audio or lyrics with no language
  can be edited too.
- The genre, when editing one song or several, is chosen from a list of the
  library's genres (or "New genre…"), so the same spelling is used again.
- Hide a library from your All music (and its search and browser) with the
  eye beside it in the sidebar or on Libraries & scans; crossed out while
  hidden. Each person's own; the library still opens on its own. Hidden
  libraries are also left out of Library health (unless chosen by name),
  Scan, the damage check and the Inbox's choice of library. Hiding the library
  you are looking at takes you to All music.
- Look up fills in the genre: MusicBrainz's most-voted for the release or
  its album (written as tags have them, "Pop Rock"), or another of its top
  five. Like every field, by default only where a song has none.
- A built-in **Mixes** smart playlist: songs in a mixes library, over 20
  minutes long, or with the genre Mixes, Mix or DJ Mix. **Unfinished** now
  holds only the songs of Mixes you stopped part way (it did any song).
  Rules can test a song's Library kind.
- Settings → Playlists lists your smart playlists: Show (in the sidebar or
  not), Edit rules…, and for built-in ones Back to the default.
- The info window has Copy name beside the file's path along the bottom.
- Saving details into an MP3 whose tag claims more than it holds (running on
  over the first bytes of the audio, which no player plays) works.
- Saving details into an MP3 with only an old ID3v1 tag adds an ID3v2 tag
  (with the old tag's details), so any genre and longer names fit.
- Saving details into a file with damaged tags works (what cannot be read,
  such as a year of blank spaces, is left out; the plan says so), and MP3s
  keep their rating and play count frames exactly as they were.
- Saving details into an MP3 whose audio starts like an AAC frame no longer
  fails (the file is opened as its extension says first).
- Song details can be written into WMA files (only their tags change; the
  audio and other attributes stay byte for byte). WMA's own names for sort
  order, compilation and MusicBrainz ids are read too.
- Settings → Activity (admins): every device signed in, by person, with
  the song it is playing now and how far in (each player says so every 20
  seconds), Sign out for any device, and the plays of late, everyone's or
  one person's, with how much of each was heard.
- A Better copy column in the song list: ▲ FLAC, ▲ 320k MP3 and so on
  where a clearly better-sounding copy of the song (lossless over lossy,
  more bits or a higher sample rate, or 64 kbit/s more) is elsewhere in
  the library; a click goes to it. Shown once to everyone, and sortable.
- Show one copy of each song (Settings → Playlists, each person's own): the
  song list, search and smart playlists show only the best copy of a song
  that is in the library more than once (the same artist, title and
  length): undamaged, lossless over lossy, the higher bit rate, the album's
  own copy over a compilation's. Albums, folders and the browser still
  show every track, so compilations stay whole; nothing is moved. Library
  health → Duplicates marks the copy shown, and Show this copy picks
  another.
- Library health → Damaged M4A files: M4As another tag editor left with a
  table of contents running over their audio (they play a moment, or
  nothing, anywhere). A repair rebuilds the table from the audio on a
  copy, kept only if ffmpeg then plays the whole song without an error;
  the original goes to the library's trash, and Undo in the History puts
  it back. Files that fail are left as they were, with the reason.
  Editing such a file's details now says it is damaged, instead of
  failing with the tag library's error.
- Manage → Trash (admins): what each library's `.aoede-trash` holds (originals of
  edited songs, songs taken out), its size in the sidebar, and emptying it,
  all at once, per library or one batch at a time. Settings is 20% larger.
- Settings → Editing: “After saving, close the info window and show the song
  in the list” can be turned off.
- Editing several songs lays out Track and Disc as “… of …”, as for one song.
- Song list columns move: drag a heading onto another, or use ◂ ▸ in the
  right-click menu; "Usual order" there puts them back.
- Libraries & scans ends with a row adding up tracks, hours, size, missing
  and unreadable.
- After saving a song's details the info window closes and the song is
  chosen in the list, in the middle, to check it (in All music when the list
  it was in no longer holds it); Undo is on the note in the play bar.
- The info window (I) opens in the editor for whoever may edit (a setting on
  the Editing tab turns it off); Cancel shows the details as they are.
- Look up leaves the info window under it usable: move it, switch tabs,
  edit. Esc closes only Look up.
- Look up by a song's title (Song title box): the releases that song is on,
  narrowed by the artist or album when given.
- Look up by the artist alone: leave the album empty, and the songs' titles
  are looked for among that artist's recordings; the releases holding the
  most of them come first.
- Look up shows it is searching: a spinner, the seconds so far, and a note
  when MusicBrainz is slow to answer.
- **Go to** (Ctrl+K, ⌘K): type part of a name to jump to All music, a
  library, a playlist or a Manage page; the song list then has the keyboard.
- Every window moves: drag it by its heading or title, or by its empty
  edge; double-click there to put it back. The info window is bigger and shows the file's path along the bottom.
- Dragging songs onto a playlist marks the one under the pointer clearly
  (“＋ Add here”). Library and Manage in the sidebar are indented like the
  playlists.
- **Scan a folder…** on Libraries & scans: read one folder (say a genre)
  again, keeping its songs' plays, ratings and playlist places; or forget
  its songs and read them again as new. Files are never changed.
- **Look up…** shows for every song: one with no album name looks up its
  folder (a "CD 1" folder brings its sister discs), with titles, track and
  disc numbers taken from file names such as "(01) cd1 Tenchi.mp3".
- Choosing several songs: Shift-click or Shift+arrows for a run, Ctrl-click
  (⌘ on a Mac) for one more, Ctrl+A for all. Ratings, love, P, Delete (in
  a playlist), dragging and the right-click menu act on all of them; **I**
  edits them together, iTunes-style (shared values shown, *Mixed* where
  they differ, only changed fields written; up to 5,000 songs).
- **Look up…** in a song's info finds its album on MusicBrainz: the
  releases that could be it, exact matches first, then song by song what
  one would change (fill in only what is missing, by default, or replace),
  written through an edit plan with MusicBrainz IDs. Answers are cached for
  a week; `AOEDE_MUSICBRAINZ_URL` points at a mirror.
- **Guessed** (G) beside Browser shows only songs whose title, artist or
  album was guessed from the file name, to fill them in one by one.

### Changed

- Signing in asks for a name once there is more than one person (it is
  remembered in the browser). The existing password and everything kept so
  far now belong to the first person, called "admin" (rename them on the
  Users tab).
- Export and import cover your own ratings, plays and playlists; backups
  (everyone's) are for admins, so for others that tab is called Export.
- The activity log shows an admin everyone's sign-ins, with names; others
  see their own.
- Library names are unique whatever their case.
- The starter playlist *Mixes I didn't finish* is now *Unfinished*.
- Database schema 14.

### Fixed

- Scrolling fast through a big library: the rows where you stop now show
  in about half a second. The list no longer asks for every page it flies
  past (pages load once scrolling settles, those scrolled past are
  cancelled), counts the songs only once, and a page that failed to load
  is tried again instead of staying blank.

## [0.1.0] - 2026-12-16

The first release: a self-hosted music library and player for the
browser, for one person's own collection, on a small Linux container.

### Added

- Backups (Settings → Backups, `aoede backup`): a checked copy of the
  database made daily and on demand, listed, downloadable; `aoede restore`
  puts one back (with Aoede stopped) and keeps the one it replaced.
- Export and import of ratings, loved songs, play counts, places in mixes
  and playlists as JSON (Settings → Backups, `aoede export`/`import`).
  Songs are found by path, then by their tags; an import only adds.
- Download a playlist for a phone: a zip of the original files in the
  playlist's order with an `.m3u8`, to unzip into the phone's Music
  folder. Songs: ⋯ → Download the file. Nothing on the server changes.
- Phones: two quick taps play a song or open an album, the sidebar opens
  over the page from ☰, and the top and play bars fit the screen.
- The song playing shows ▶ before its title in the list (❚❚ when paused).
- The sidebar folds away with ☰ or `\`, and stays as you left it.
- About, in Settings: who made Aoede, where its name comes from, and that
  it is not affiliated with anything else of that name.
- Gapless playback: 20 seconds before a song ends the next one is fetched
  into a second audio element, which starts the moment the first ends.
  Skipping to it with Next is instant too.
- Volume levelling (schema 10), in Settings: Automatic (the album's level,
  or each song's while shuffling), Album, Song, or Off. It uses the
  song's ReplayGain tags, or else the loudness Aoede measures (EBU R128)
  during Check for damage on Library health; it never turns a song up
  so far that it clips. The info window shows the level used.
- Library health (schema 9), under Manage:
  - **Check for damage** decodes every file in full (ffmpeg) in the
    background at low priority, and tests FLAC files against their own
    checksum (`flac -t`); it says where the damage starts, and checks a
    file again only when it changes. Damaged songs are flagged with ⚠ in
    the lists, never hidden or moved.
  - A report of duplicates (same file, or same artist, title and length,
    with the copy to keep suggested), missing and unreadable files,
    leftovers that are not music (`Thumbs.db`, archives…, found by scans),
    albums split by disagreeing tags, one artist spelled several ways,
    folders without artwork, albums without track numbers or album artist,
    and files off the naming template.
  - Fixes you approve: move duplicates and leftovers to the library's
    `.aoede-trash/` folder (a plan, like adding; a duplicate's plays,
    rating and playlist places go to the copy kept), and forget songs whose
    files are gone.

- Adding music (schema 8): drop files or folders anywhere on the page (or
  use the Inbox's buttons). Uploads wait in an inbox on Aoede's own disk,
  with their tags read and copies of songs already in the library marked.
  Choose a library; a naming template per library proposes where each file
  goes (or type a path). "Add to the library" shows the plan first; each
  file is then copied, read back and checked, and never put over an
  existing file. Added songs are in the library at once, no scan needed.
  Cue sheets and pictures uploaded with music go along with it. Every
  change is logged ("Changes made to files").
- The Inbox says plainly when a library cannot be written to (read-only
  share, no permission) or new files would get another owner.

- Mixes (schema 7): a long file with a `.cue` sheet beside it, or chapters
  inside it (MP4/M4B, MP3, FLAC's cue sheet tag), shows the chapter playing
  in the play bar; click it for the list. `[` and `]` (and the buttons and
  media keys) move between chapters; the seek bar marks where each starts.
  Scans look for chapters only in files that are new or changed, or whose
  folder changed; only files of 10 minutes or more are opened for them.
- Resume: songs in a mixes or audiobooks library, and any song of 20
  minutes or more, carry on where you stopped, on any device ("Start over"
  in the note that says so). New starter: *Mixes I didn't finish*; smart
  playlist rules "Stopped part way" and "Chapters".

- Playlists (schema 6): plain playlists in their own order, folders, and
  smart playlists picked by rules on any field (text, numbers, dates,
  rating, loved, plays, library, other playlists), nested "all"/"any"
  groups, and a limit by songs, time or size chosen at random, most
  played and so on. Starters: Recently added, Recently played, Top 25 most
  played, Never played, Loved, Five stars.
- Add songs with `P`, the right-click menu, or by dragging them onto a
  playlist; reorder by dragging or `Alt`+`↑`/`↓`; `Delete` takes a song out.
  "Save as playlist" freezes a smart playlist's songs.
- `.m3u` import (on the page, or `aoede playlist import`) finds songs by
  the end of their path, so lists made elsewhere still work; export as
  `.m3u8`.
- Right-click menus for songs and playlists (also the Menu key).
- Columns can be resized by dragging the edge of a heading (double-click
  for the usual width).
- A visualizer (bars, mirror or scope; behind or above the play bar), in
  Settings → Player.
- Click the time after the seek bar to show the time left.

- Sign-in. One password; the first is chosen in the browser with a setup
  code from the server (`aoede setup-code`), or set with `aoede password`.
  "Keep me signed in" lasts six months of not using it. Settings → Account:
  change the password, see and sign out devices, and the activity log.
  Wrong passwords are slowed down per address.
- Plays, skips, ratings and loved songs (schema 5). A play counts after
  half the song or 4 minutes (mixes: 30 minutes or the end). New columns:
  ♥, Rating, Plays, Last played, each sortable; `1`–`5` rate, `0` clears,
  `L` loves; a ♥ in the player; the info window shows recent listens.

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
- The library view: a sidebar of libraries, search as you type (every
  word matches the start of a word in title, artist, album, composer, genre
  or file name), a Genre → Artist → Album column browser, a song list that
  scrolls smoothly through 150,000 songs (sort by any column; right-click
  the header to choose columns), and an album grid with cover pictures
  (embedded, else the folder's). Driven from the keyboard: `/`, arrows,
  `J`/`K`, `B`, `V`, `?`.
- Albums stay together: compilations with several artists go under
  "Various Artists", "(Disc 1)"-style markers are dropped so box sets split
  in CD1/CD2 folders are one album, tracks borrow a missing album artist
  from their album mates, and "Band feat. Guest" files under Band.
  Unknown artists and albums sort last.
- The libraries and scan page is under **Libraries & scans**.
- Playing. Files browsers can play are streamed as they are, with instant
  seeking; others are converted as they play (ALAC, AIFF, APE and WavPack
  to FLAC, nothing lost; WMA and other lossy formats to MP3), and seeking
  in those restarts the conversion at that time. At most three
  conversions run at once.
- A now-playing bar (shuffle, repeat off/queue/song, seek, volume), media
  keys and lock-screen controls, and a queue panel (`Q`). `Enter` plays the
  songs shown from the selected one, `Shift+Enter` plays a song or album
  next, `+` adds it to the end. The queue is kept on the server: a reload
  or another browser carries on paused at the same place.
- Song info (`I`, or the ⓘ in the play bar): details, artwork, sort names
  and the file (full location, file name, codec, container, sample rate,
  encoder, ReplayGain), laid out like iTunes' Get Info; Page Up and Page
  Down step through the list.
- The seek bar shows the song's waveform, measured once per song and kept.
- Settings (⚙ or `,`), per browser, in tabs: theme (system, light, dark)
  and colors (the FreshRSS Android palettes, glass ones included); the play
  bar at the bottom or top; data saver.
- `Space` always plays or pauses, even after clicking a button.
- Files without tags get a title, artist and album guessed from the file
  name (`Artist - Title`, underscores, a trailing site name such as
  `choons.net` as the album, track numbers and lengths dropped), shown
  slanted in another color. Nothing is written to the files.
- Waveforms are kept in the database. A library can have its scans work
  them out ahead of time, one song at a time at the lowest CPU priority
  (Libraries & scans → Waveforms, or `aoede library waveforms <name> on`).
- Settings → Player: a plain seek bar instead of the waveform. The mouse
  wheel seeks over the seek bar (5 s, 30 s with Shift) and changes the
  volume over the volume slider; `M` mutes.
- Settings → Network: how this browser reaches Aoede, a speed check with
  advice, data saver, and changing the port. The old port stays open until
  something has connected on the new one, so a change cannot lock you out;
  `aoede network port reset` goes back to the settings file's port.
- Settings and info windows keep one size whichever tab is open.
- Data saver: a per-browser switch that streams every song as 128 kbit/s
  Opus, for listening away from home., hours, size, missing and
  unreadable files, and shows a scan's progress live.
- `tools/survey.py`: a read-only check of a music folder for damaged files,
  with tags and audio details.

### Fixed

- Double-clicking a song that was not selected yet did not play it.
- Songs started from the list on a phone did not play: the audio routing
  for volume levelling now starts on the first tap or key press.

[Unreleased]: https://github.com/crome1394/aoede/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/crome1394/aoede/releases/tag/v0.1.0
