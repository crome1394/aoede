//! Scanning real files, made with ffmpeg in a throwaway folder.

use std::path::{Path, PathBuf};
use std::process::Command;

use aoede::scan::{Progress, Scanner};
use aoede::{db, library, scan};

struct Lab {
    dir: PathBuf,
    music: PathBuf,
}

impl Lab {
    fn new(name: &str) -> Option<Self> {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            eprintln!("ffmpeg not installed; skipping");
            return None;
        }
        let dir = std::env::temp_dir().join(format!("aoede-scan-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        Some(Self { dir, music })
    }

    fn db(&self) -> PathBuf {
        self.dir.join("aoede.db")
    }

    /// A few seconds of tone with tags; `hz` makes each file's audio differ.
    fn make(&self, rel: &str, hz: u32, tags: &[(&str, &str)]) {
        let out = self.music.join(rel);
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-v", "error", "-y", "-f", "lavfi", "-i", &format!("sine=frequency={hz}:duration=3")]);
        for (k, v) in tags {
            cmd.args(["-metadata", &format!("{k}={v}")]);
        }
        assert!(cmd.arg(&out).status().unwrap().success(), "ffmpeg failed for {rel}");
    }

    fn scan(&self, full: bool) -> Progress {
        let s = Scanner::default();
        s.run(&self.db(), &self.dir, &[], full).unwrap();
        s.progress.lock().clone()
    }

    fn id_of(&self, path: &str) -> Option<i64> {
        db::open(&self.db()).unwrap().query_row("SELECT id FROM tracks WHERE path = ?1", [path], |r| r.get(0)).ok()
    }

    fn field(&self, id: i64, column: &str) -> String {
        db::open(&self.db())
            .unwrap()
            .query_row(&format!("SELECT coalesce({column}, '') || '' FROM tracks WHERE id = ?1"), [id], |r| r.get(0))
            .unwrap()
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn mv(from: &Path, to: &Path) {
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::rename(from, to).unwrap();
}

#[test]
fn scans_keep_track_identity_and_never_trust_an_empty_share() {
    let Some(lab) = Lab::new("identity") else { return };
    lab.make("A/01.mp3", 440, &[("title", "One"), ("artist", "Band"), ("album_artist", "Band"), ("album", "First"), ("track", "1/9"), ("date", "1985")]);
    lab.make("A/02.flac", 550, &[("title", "Two"), ("artist", "Band"), ("album", "First"), ("disc", "2")]);
    lab.make("B/c.m4a", 660, &[("title", "Three")]);
    lab.make(".hidden/x.mp3", 770, &[]);
    lab.make("@eaDir/y.mp3", 880, &[]);
    std::fs::write(lab.music.join("B/cover.jpg"), b"not really a picture").unwrap();
    std::fs::write(lab.music.join("bad.mp3"), "this is not audio ".repeat(1000)).unwrap();
    std::fs::write(lab.music.join("notes.txt"), "hello").unwrap();

    let conn = db::open(&lab.db()).unwrap();
    let lib = library::add(&conn, "Test", &lab.music, "music").unwrap();
    assert!(library::add(&conn, "Again", &lab.music.join("A"), "music").is_err(), "overlapping libraries are refused");

    // First scan: three tracks and one unreadable file; hidden and NAS folders left out.
    let p = lab.scan(false);
    assert_eq!((p.added, p.unreadable, p.missing, p.errors), (4, 1, 0, 0), "{p:?}");
    assert_eq!(scan::counts(&conn, lib.id).unwrap(), (3, 0, 1));
    let one = lab.id_of("A/01.mp3").unwrap();
    assert_eq!(lab.field(one, "title"), "One");
    assert_eq!(lab.field(one, "album_artist"), "Band");
    assert_eq!(lab.field(one, "track_no"), "1");
    assert_eq!(lab.field(one, "year"), "1985");
    assert_eq!(lab.field(one, "format"), "mpeg");
    assert!(lab.field(one, "duration_ms").parse::<i64>().unwrap() > 2900);
    let cover: String = conn.query_row("SELECT cover FROM folders WHERE path = 'B'", [], |r| r.get(0)).unwrap();
    assert_eq!(cover, "cover.jpg");
    assert!(lab.id_of(".hidden/x.mp3").is_none() && lab.id_of("@eaDir/y.mp3").is_none());

    // Nothing changed: a quick scan reads no file.
    let p = lab.scan(false);
    assert_eq!((p.files_read, p.added, p.updated, p.missing), (0, 0, 0, 0), "{p:?}");

    // Renamed into a new folder: the same track, with its new path.
    let two = lab.id_of("A/02.flac").unwrap();
    mv(&lab.music.join("A/02.flac"), &lab.music.join("C/Two.flac"));
    let p = lab.scan(false);
    assert_eq!((p.moved, p.added, p.missing), (1, 0, 0), "{p:?}");
    assert_eq!(lab.id_of("C/Two.flac"), Some(two));
    assert_eq!(lab.field(two, "disc_no"), "2");

    // Deleted: kept, marked missing. Put back: the same track again.
    let three = lab.id_of("B/c.m4a").unwrap();
    mv(&lab.music.join("B/c.m4a"), &lab.dir.join("c.m4a"));
    let p = lab.scan(false);
    assert_eq!(p.missing, 1, "{p:?}");
    assert_eq!(lab.field(three, "status"), "missing");
    mv(&lab.dir.join("c.m4a"), &lab.music.join("B/elsewhere/c.m4a"));
    let p = lab.scan(false);
    assert_eq!((p.moved, p.added), (1, 0), "{p:?}");
    assert_eq!(lab.id_of("B/elsewhere/c.m4a"), Some(three));
    assert_eq!(lab.field(three, "status"), "ok");

    // The share looks empty (not mounted): refused, nothing marked missing.
    let away = lab.dir.join("away");
    std::fs::rename(&lab.music, &away).unwrap();
    std::fs::create_dir(&lab.music).unwrap();
    let s = Scanner::default();
    let err = s.run(&lab.db(), &lab.dir, &[], false).unwrap_err();
    assert!(format!("{err:#}").contains("mounted"), "{err:#}");
    assert_eq!(scan::counts(&conn, lib.id).unwrap(), (3, 0, 1));
    assert!(!s.progress.lock().running && s.progress.lock().error.is_some());
    std::fs::remove_dir(&lab.music).unwrap();
    std::fs::rename(&away, &lab.music).unwrap();

    // Tags edited in place (the folder's time does not change): only a
    // full scan notices, and it is still the same track.
    let edited = lab.dir.join("edited.mp3");
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-y", "-i"]).arg(lab.music.join("A/01.mp3"));
    cmd.args(["-c", "copy", "-metadata", "title=One (edited)"]).arg(&edited);
    assert!(cmd.status().unwrap().success());
    std::fs::write(lab.music.join("A/01.mp3"), std::fs::read(&edited).unwrap()).unwrap();
    let p = lab.scan(false);
    assert_eq!(p.updated, 0, "a quick scan skips unchanged folders: {p:?}");
    let p = lab.scan(true);
    assert_eq!((p.updated, p.added, p.moved), (1, 0, 0), "{p:?}");
    assert_eq!(lab.id_of("A/01.mp3"), Some(one));
    assert_eq!(lab.field(one, "title"), "One (edited)");

    // A skipped folder's tracks are left out of the index (kept, as missing).
    library::set_skip(&conn, lib.id, "C", true).unwrap();
    let p = lab.scan(false);
    assert_eq!(p.missing, 1, "{p:?}");
    assert_eq!(lab.field(two, "status"), "missing");
}

#[test]
fn only_one_scan_at_a_time() {
    let Some(lab) = Lab::new("lock") else { return };
    let held = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(lab.dir.join("scan.lock")).unwrap();
    held.try_lock().unwrap();
    let s = Scanner::default();
    let err = s.run(&lab.db(), &lab.dir, &[], false).unwrap_err();
    assert!(format!("{err}").contains("already"));
    assert!(!s.progress.lock().running);
}
