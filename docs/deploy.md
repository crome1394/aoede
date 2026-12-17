# Deploying Aoede

Aoede is one binary with its web interface built in, plus a systemd
service. It runs on any Debian or Ubuntu machine; these steps use a Proxmox
LXC with the music on a NAS.

## What it needs

| | |
|---|---|
| System | Debian 13 or Ubuntu 24.04 (glibc 2.34 or newer), x86-64 |
| Resources | 1–2 CPU cores, 1 GB RAM, 16 GB disk for a library of about 150,000 files (the database and artwork cache grow with the library) |
| Packages | `ffmpeg`, `flac`, `curl` (`install.sh` adds them) |
| Music | A folder the service user can read, and write to if you want uploads |

## 1. The container (Proxmox)

Create an unprivileged Debian 13 container. An unprivileged container
cannot mount NFS itself, so mount the share on the Proxmox host and pass
the folder in:

```sh
# On the host: the share, in /etc/fstab
nas.example.com:/volume1/Music /mnt/music nfs rw,hard,nofail,_netdev 0 0

# Pass it into container 210, read-only to start with
pct set 210 --mp0 /mnt/music,mp=/mnt/music,backup=0,shared=1,ro=1
```

`backup=0` keeps the music out of the container's Proxmox backups.
Drop `ro=1` when you want Aoede to save uploads.

### File owners on the NAS

Proxmox shifts every user ID in an unprivileged container by 100000 on
the host: user 1000 inside is 101000 outside. NFS stores whatever ID the
host sends, so files Aoede writes would land on the NAS as 101000, not as
the user who owns the rest of your music.

The fix is to pass one user and one group straight through. Find out who
owns the music on the host:

```sh
ls -ln /mnt/music | head        # e.g. 1000 100
```

Allow the host to hand those IDs to containers (once per host):

```sh
echo "root:1000:1" >> /etc/subuid
echo "root:100:1"  >> /etc/subgid
```

Then, with the container stopped, add these lines to
`/etc/pve/lxc/<id>.conf` (shown for owner 1000, group 100; every other
ID keeps the normal shift):

```
lxc.idmap: u 0 100000 1000
lxc.idmap: u 1000 1000 1
lxc.idmap: u 1001 101001 64535
lxc.idmap: g 0 100000 100
lxc.idmap: g 100 100 1
lxc.idmap: g 101 100101 65435
```

Inside the container, create the service user with that ID before
installing:

```sh
useradd --system --uid 1000 --gid 100 --home-dir /var/lib/aoede \
  --create-home --shell /usr/sbin/nologin aoede
```

Check: `ls -ln /mnt/music` inside the container should show the same
owner as on the host, not `65534` (nobody).

## 2. Install

From a checkout, on a machine with Rust:

```sh
deploy/push.sh root@192.0.2.10      # or a Host alias from ~/.ssh/config
```

It builds Aoede, copies the binary and `deploy/` to the server and runs
`deploy/install.sh` there. On the server itself you can also run
`./deploy/install.sh ./aoede` from a folder holding both.

`install.sh` creates the `aoede` user (unless it exists), `/var/lib/aoede`,
`/etc/aoede.env` (first time only) and the `aoede` systemd service, then
waits until the new version answers.

## 3. Settings

Every setting is in `/etc/aoede.env`, with an explanation. To reach Aoede
from other machines:

```sh
AOEDE_ADDR=0.0.0.0:3050
AOEDE_ALLOW_FROM=192.0.2.0/24       # your home network
```

then `systemctl restart aoede` and open `http://<server>:3050`.
In Proxmox, also allow TCP 3050 in the container's firewall.

### Your password

Aoede asks for a password before showing anything. The first time, it
asks you to choose one for the first person, an admin named "admin", with
a setup code that only someone on the server can make:

```sh
runuser -u aoede -- aoede setup-code     # works once, for a day
```

Or set it straight from the server's terminal (this signs every device
out):

```sh
runuser -u aoede -- aoede password
```

A forgotten password is replaced the same way: a new setup code, then
**Forgot the password?** on the sign-in screen. Settings → Account lists
the signed-in devices (any can be signed out) and every sign-in and wrong
password. After five wrong passwords from one address, it must wait,
longer after each further miss (up to an hour).

Set up HTTPS (below) before signing in from other machines: over plain
HTTP the password crosses the network readable.

### Other people

Everyone in the house can have their own name and password, with their
own playlists, ratings, plays and queue. An admin adds them in Settings →
Users (and can rename people there, starting with "admin"), or on the
server:

```sh
runuser -u aoede -- aoede user add Sam         # asks for a password
runuser -u aoede -- aoede user list
runuser -u aoede -- aoede password Sam         # a forgotten password
```

What each may do besides listening:

| Permission | Allows |
|---|---|
| Add music | The inbox: upload, add files to a library, naming |
| Fix the library | Scans; Library health: damage, duplicates, moving files to the trash; editing song details |
| Admin | Everything, plus people, backups and the server's port |

With none, someone listens and keeps their own playlists, and nothing
they do changes the library for anyone else. Once there is more than one
person, signing in asks for a name.

## 4. Add your music

On the page, an admin opens **Libraries & scans → Add a library…**, names
it and picks its folder on the server; **Change…** renames a library, points
it at another folder, or leaves folders inside it out of scans, and
**Remove…** takes it out of Aoede (the files are not touched). Or on the
server, as the service user:

```sh
runuser -u aoede -- aoede library add Music /mnt/music
runuser -u aoede -- aoede library add Mixes /mnt/mixes --kind mixes
runuser -u aoede -- aoede library skip Music AudioBooks   # leave a folder out
runuser -u aoede -- aoede scan                            # or Scan on the page
```

Pointing a library at another folder (`aoede library move Music /mnt/music`)
keeps its songs: the next scan finds each one where the same file now is
(by size and content), with its plays, ratings and playlist places. Songs
not found show as missing until Library health forgets them.

Scans run only when you start them, and only read the music. Use
**Full scan** (`aoede scan --full`) after editing tags with another
program; a normal scan only looks at folders where files were added,
removed or renamed.

### Playlists from elsewhere

An `.m3u` playlist can be imported on the page (+ next to Playlists), or
on the server:

```sh
runuser -u aoede -- aoede playlist import "/mnt/music/Some list.m3u"
```

Songs are found by the end of their path, so a playlist written on
another computer, or before the music moved, still finds them. Entries it
cannot find are listed.

### Taking music to a phone

A playlist's ⤓ Download (or ⋯ → Download for a phone) gives one zip: the
original files, numbered in the playlist's order, and an `.m3u8` beside
them. Unzip it and copy the folder into the phone's `Music` folder; most
music players then list the playlist. Downloads only read the music.

### Letting Aoede add music

Uploads wait in the inbox on Aoede's own disk, so they work with the
music read-only. Adding them to a library needs three things; the Inbox
page says which one is missing.

1. The share passed in writable: drop `ro=1` from the `pct set` line above
   (with the container stopped).
2. New files owned like the rest of the music: the `lxc.idmap` lines and
   service user under *File owners on the NAS*.
3. The service allowed to write there. It may only write to its data
   folder until told otherwise:

   ```sh
   systemctl edit aoede
   ```

   and add, for each library folder:

   ```ini
   [Service]
   ReadWritePaths=/mnt/music
   ```

   then `systemctl restart aoede`. This is a drop-in file
   (`/etc/systemd/system/aoede.service.d/override.conf`), so upgrades,
   which replace `aoede.service`, keep it.

Aoede only writes into a library through a plan you approve on the Inbox
page; each file is checked after copying, nothing is ever overwritten, and
every change is listed under "Changes made to files".

### Editing song details

With the share writable, someone allowed to fix the library can open a
song's info (I) and choose **Edit details…**: title, artist, album artist,
album, composer, genre, year, track and disc numbers, compilation and
comment. Ticking *Apply my changes to all N songs* sets every field you
changed on the whole album, except Title, Track and Disc, which stay each
song's own. The change is shown as a plan first. Approved, each file is
copied, the copy gets the new details, and it replaces the original only
when its audio is exactly the same (checked with ffmpeg) and the details
read back right. MP3s get ID3v2.3 tags, which every player reads. WMA
files are written by Aoede itself: only the tag part at the front is
rebuilt (the `WM/…` attributes), every other attribute and the audio stay
byte for byte; protected (DRM) WMA files are refused, as are a few rarer
formats.
Where the file has no title, artist or album, the editor starts with the
name Aoede guessed from the file name (slanted); saving writes it in.
**Guessed** (G) in the toolbar lists only such songs; each one leaves the
list once its details are saved.

The original goes into the library's `.aoede-trash/plan-N` folder (`N` is
the edit's number in "Changes made to files"). Once you are happy with an
edit, delete that folder, or all of `.aoede-trash`. To keep no copies, an
admin unticks **Settings → Editing → Keep each original**. Either way
**Undo…** (in the info window after saving, and on each edit in "Changes
made to files") writes back what the files had before.

Plays, ratings and playlist places stay with the song. Editing tags with
another program instead still needs a **Full scan**.

To edit several songs at once, choose them in the list (Shift-click a run,
Ctrl-click more) and press **I**: each field shows what they share, or
*Mixed*; only the fields you change are written, into all of them.

### Scanning one folder again

On Libraries & scans, **Scan a folder…** beside a library opens a picker
of its folders. **Read again** reads every file in the chosen folder (and
the folders inside it), whatever its size and time: each song stays the
same song, with its plays, ratings, loved mark and playlist places.
**Forget and read again…** first takes the folder's songs out of Aoede,
with all of those, for everyone, then reads them in as new. It says how
many songs and marks would go before asking. Neither changes a file.

### Looking an album up

Genres come from MusicBrainz's votes for the release, or for the album
(its release group) when the release has none: the most-voted is offered,
with the next four to choose from.

With the album left empty, only the artist is used: up to three of the
songs' titles are looked for among that artist's recordings (a second
each), and the releases holding the most of them are offered.

A song with no album name is looked up by its folder: a disc folder ("CD 1",
"Disc 2") brings its sister discs, the folder above names the album, and
untagged songs' titles and numbers come from their file names.

**Look up…** in a song's info finds its album on
[MusicBrainz](https://musicbrainz.org): the releases that could be it, with
year, country, label, format and tracks. Those whose tracks all match your
songs (title and length within 3 seconds) are marked and come first.
Choosing one shows, song by song, what it would change. Each kind of detail
can be filled in only where your songs have none (the default), replaced,
or left alone; the year can be the album's first or this release's. Writing
is an edit plan like any other, with the MusicBrainz IDs added so the
album can be found again exactly. Genres are not taken from MusicBrainz.

Aoede asks MusicBrainz at most once a second and keeps its answers for a
week, sending only the album and artist names. When MusicBrainz is busy it
tries a few times, then says to try again in a minute.

## 5. HTTPS through a reverse proxy

Put Aoede behind a proxy such as Caddy, and tell it who the proxy is:

```sh
AOEDE_TRUSTED_PROXIES=192.0.2.1
AOEDE_HOSTS=music.example.com
```

## Changing the port

Settings → Network → Server port. Aoede listens on the new port as well
as the old, until something (your reverse proxy, or you) has connected on
the new one; then **Finish** closes the old port. Point the proxy at the
new port and open it in any firewall before finishing. If you are ever
locked out, on the server:

```sh
runuser -u aoede -- aoede network port reset
systemctl restart aoede
```

## Upgrades

Run `deploy/push.sh` again. `install.sh` first stops Aoede and copies the
database to `/var/lib/aoede/backups/before-upgrade-<time>.db` (the last
five are kept). The database is upgraded when the new version starts; a
database from a newer Aoede is refused rather than guessed at.

To go back: install the older version, then restore the
`before-upgrade-*.db` made just before (see below).

## Backups

Backups are copies of the database (plays, ratings, playlists, settings;
never the music) in `/var/lib/aoede/backups/`, each checked as it is made
(names carry the time in UTC; the page shows local time):

| Kind | Made | Kept |
|---|---|---|
| daily | once a day while Aoede runs | last 7 |
| manual | Settings → Backups → Back up now, or `aoede backup` | last 10 |
| before-upgrade | by `install.sh` | last 5 |
| before-restore | the database a restore replaced | last 5 |

Each is about the size of the database (around 100 MB for 150,000
songs). To keep copies off the container too, download one from
Settings → Backups, or copy the folder from the host now and then.

To restore one:

```sh
systemctl stop aoede
aoede backup list
aoede restore aoede-daily-2026-12-16-040000.db   # a name, or a file
systemctl start aoede
```

`restore` refuses while Aoede runs, checks the backup first, and keeps
the database it replaces as a `before-restore` backup.

**Export** (Settings → Backups, or `aoede export <file.json>`) writes
ratings, loved songs, play counts, places in mixes and playlists as JSON;
**import** takes them back into any Aoede, finding songs by path or, if
they moved, by their tags. It is the way across a rebuilt database or a
reorganised library.

## When something is wrong

| Symptom | Look at |
|---|---|
| The service won't start | `journalctl -u aoede -n 50` |
| Music folder shows owner 65534 | The ID mapping (above) is missing or wrong |
| Page doesn't load from another machine | `AOEDE_ADDR`, `AOEDE_ALLOW_FROM`, the container firewall |
