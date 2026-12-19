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

    /// A quiet, low-bitrate file of `seconds`, quick to make.
    fn make_long(&self, rel: &str, seconds: u32) {
        let out = self.music.join(rel);
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let ok = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &format!("anullsrc=r=8000:cl=mono:d={seconds}"), "-b:a", "8k"])
            .arg(&out)
            .status()
            .unwrap()
            .success();
        assert!(ok, "ffmpeg failed for {rel}");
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

#[test]
fn browsing_searching_and_art() {
    use aoede::browse::{self, Filter};
    let Some(lab) = Lab::new("browse") else { return };
    // A compilation without album-artist tags, with a folder picture.
    lab.make("Hits/01.mp3", 440, &[("title", "Say You, Say Me"), ("artist", "Lionel Richie"), ("album", "Hits of 1985 (Disc 1)"), ("genre", "Pop"), ("date", "1985")]);
    lab.make("Hits/02.mp3", 550, &[("title", "Crazy For You"), ("artist", "Madonna"), ("album", "Hits of 1985 (Disc 1)"), ("genre", "Pop"), ("date", "1985")]);
    let mut png = Vec::new();
    image::RgbImage::from_pixel(300, 300, image::Rgb([10, 200, 90]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    std::fs::write(lab.music.join("Hits/folder.png"), &png).unwrap();
    // An album whose track has its own embedded cover.
    lab.make("Tron/plain.mp3", 660, &[("title", "Derezzed"), ("artist", "Daft Punk"), ("album", "TRON: Legacy"), ("genre", "Soundtrack"), ("date", "2010")]);
    std::fs::write(lab.dir.join("cover.png"), &png).unwrap();
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(lab.music.join("Tron/plain.mp3"))
        .arg("-i")
        .arg(lab.dir.join("cover.png"))
        .args(["-map", "0", "-map", "1", "-c", "copy", "-id3v2_version", "3", "-disposition:v", "attached_pic"])
        .arg(lab.music.join("Tron/01.mp3"))
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::remove_file(lab.music.join("Tron/plain.mp3")).unwrap();
    // No tags at all: found by its file name.
    lab.make("Mixes/DJ Scorch - Forever Hardcore.mp3", 770, &[]);

    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Test", &lab.music, "music").unwrap();
    lab.scan(false);

    let all = yours();
    let cols = browse::columns(&conn, &all).unwrap();
    let names = |v: &[browse::Entry]| v.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&cols.genres), ["Pop", "Soundtrack", ""]);
    // The untagged mix's artist comes from its file name, marked as such.
    assert_eq!(names(&cols.artists), ["Daft Punk", "DJ Scorch", "Various Artists"]);
    assert!(cols.artists[1].guessed && !cols.artists[0].guessed);
    let hits = cols.albums.iter().find(|a| a.album == "Hits of 1985").expect("disc marker removed, one album");
    assert_eq!((hits.artist.as_str(), hits.tracks, hits.year), ("Various Artists", 2, Some(1985)));

    // Narrowing: artists follow the genre, albums follow genre and artist.
    let pop = Filter { genre: Some("pop".into()), ..yours() };
    let cols = browse::columns(&conn, &pop).unwrap();
    assert_eq!(names(&cols.artists), ["Various Artists"]);
    assert_eq!(cols.genres.len(), 3, "the genre column itself is not narrowed");
    let none = Filter { genre: Some(String::new()), ..yours() };
    let page = browse::tracks(&conn, &none, "artist", false, 0, 50).unwrap();
    assert_eq!(page.total, 1);
    assert_eq!((page.rows[0].title.as_str(), page.rows[0].artist.as_str()), ("Forever Hardcore", "DJ Scorch"));
    assert_eq!(page.rows[0].guessed, 1 | 2, "title and artist guessed, album not");

    // Search: word starts, any field, file names included.
    let search = |q: &str| browse::tracks(&conn, &Filter { q: Some(q.into()), ..yours() }, "title", false, 0, 50).unwrap();
    assert_eq!(search("crazy").total, 1);
    assert_eq!(search("say you").rows[0].artist, "Lionel Richie");
    assert_eq!(search("hardc").total, 1);
    assert_eq!(search("madonna pop").total, 1);
    assert_eq!(search("madonna soundtrack").total, 0);

    // Sorting and paging.
    let by_title = browse::tracks(&conn, &all, "title", false, 0, 2).unwrap();
    assert_eq!((by_title.total, by_title.rows.len()), (4, 2));
    assert_eq!(by_title.rows[0].title, "Crazy For You");
    let by_year = browse::tracks(&conn, &all, "year", true, 0, 50).unwrap();
    assert_eq!(by_year.rows[0].title, "Derezzed");

    // Art: embedded cover, folder picture, none.
    let cache = lab.dir.join("art");
    let id = |title: &str| search(title).rows[0].id;
    for (track, expect) in [(id("derezzed"), true), (id("crazy"), true), (id("hardcore"), false)] {
        let src = aoede::art::locate(&conn, track).unwrap().unwrap();
        let thumb = aoede::art::thumbnail(&src, &cache, track, 64).unwrap();
        assert_eq!(thumb.is_some(), expect, "track {track}");
        if let Some(t) = thumb {
            let img = image::open(t).unwrap();
            assert_eq!((img.width(), img.height()), (64, 64));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn playing_direct_and_converted() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let Some(lab) = Lab::new("play") else { return };
    lab.make("a.mp3", 440, &[("title", "Direct")]);
    lab.make("b.wma", 550, &[("title", "Windows")]);
    let alac = lab.music.join("c.m4a");
    let ok = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=660:duration=3", "-c:a", "alac", "-metadata", "title=Lossless"])
        .arg(&alac)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Test", &lab.music, "music").unwrap();
    lab.scan(false);
    let (_, app) = signed_in(conn, aoede::config::Config::for_tests(lab.dir.clone()));
    let get = |uri: String, range: Option<&'static str>| {
        let app = app.clone();
        async move {
            let mut req = Request::get(uri).header("host", "localhost");
            if let Some(r) = range {
                req = req.header("range", r);
            }
            let res = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
            let status = res.status();
            let headers = res.headers().clone();
            (status, headers, res.into_body().collect().await.unwrap().to_bytes())
        }
    };
    let id = |name: &str| lab.id_of(name).unwrap();

    // A file browsers play: sent as it is, in ranges.
    let (status, h, whole) = get(format!("/api/stream/{}", id("a.mp3")), None).await;
    assert_eq!((status, &h["content-type"], &h["accept-ranges"]), (StatusCode::OK, &"audio/mpeg".parse().unwrap(), &"bytes".parse().unwrap()));
    assert_eq!(whole.len() as u64, std::fs::metadata(lab.music.join("a.mp3")).unwrap().len());
    let (status, h, part) = get(format!("/api/stream/{}", id("a.mp3")), Some("bytes=100-199")).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(h["content-range"], format!("bytes 100-199/{}", whole.len()));
    assert_eq!(&part[..], &whole[100..200]);
    let (status, _, _) = get(format!("/api/stream/{}", id("a.mp3")), Some("bytes=999999-")).await;
    assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);

    // What the player is told before playing.
    let (_, _, info) = get(format!("/api/play/{}", id("b.wma")), None).await;
    let info: serde_json::Value = serde_json::from_slice(&info).unwrap();
    assert_eq!((info["delivery"].as_str(), info["converted"].as_bool()), (Some("mp3"), Some(true)));
    assert_eq!(info["track"]["title"], "Windows");
    let (_, _, info) = get(format!("/api/play/{}", id("a.mp3")), None).await;
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&info).unwrap()["delivery"], "direct");

    // WMA becomes MP3, ALAC becomes FLAC; a later start gives a shorter stream.
    let (status, h, mp3) = get(format!("/api/stream/{}", id("b.wma")), None).await;
    assert_eq!((status, &h["content-type"]), (StatusCode::OK, &"audio/mpeg".parse().unwrap()));
    assert!(mp3.len() > 10_000, "{}", mp3.len());
    let (_, h, flac) = get(format!("/api/stream/{}", id("c.m4a")), None).await;
    assert_eq!(h["content-type"], "audio/flac");
    assert_eq!(&flac[..4], b"fLaC");
    let (_, _, later) = get(format!("/api/stream/{}?start=2", id("b.wma")), None).await;
    assert!(later.len() < mp3.len() / 2, "{} vs {}", later.len(), mp3.len());

    // Data saver: anything as Opus, which can start later too.
    let (_, _, info) = get(format!("/api/play/{}?quality=saver", id("a.mp3")), None).await;
    let info: serde_json::Value = serde_json::from_slice(&info).unwrap();
    assert_eq!((info["delivery"].as_str(), info["url"].as_str()), (Some("opus"), Some(format!("api/stream/{}?quality=saver", id("a.mp3")).as_str())));
    let (_, h, opus) = get(format!("/api/stream/{}?quality=saver&start=1", id("a.mp3")), None).await;
    assert_eq!(h["content-type"], "audio/webm");
    assert_eq!(&opus[..4], &[0x1a, 0x45, 0xdf, 0xa3]);

    // Unknown tracks are not found; nothing outside the library is reachable.
    assert_eq!(get("/api/stream/999999".into(), None).await.0, StatusCode::NOT_FOUND);

    // The queue survives a reload.
    let put = |uri: &str, body: serde_json::Value| {
        app.clone().oneshot(
            Request::put(uri).header("host", "localhost").header("content-type", "application/json").body(Body::from(body.to_string())).unwrap(),
        )
    };
    let ids = [id("a.mp3"), id("b.wma"), id("c.m4a")];
    assert_eq!(put("/api/queue", serde_json::json!({ "tracks": ids, "current": 0, "position_ms": 0 })).await.unwrap().status(), StatusCode::NO_CONTENT);
    put("/api/queue/position", serde_json::json!({ "current": 2, "position_ms": 1500 })).await.unwrap();
    let (_, _, q) = get("/api/queue".into(), None).await;
    let q: serde_json::Value = serde_json::from_slice(&q).unwrap();
    assert_eq!(q, serde_json::json!({ "tracks": ids, "current": 2, "position_ms": 1500 }));
    let (_, _, rows) = get(format!("/api/tracks/by-id?ids={},{},999", ids[2], ids[0]), None).await;
    let rows: serde_json::Value = serde_json::from_slice(&rows).unwrap();
    assert_eq!(rows.as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap()).collect::<Vec<_>>(), ["Lossless", "Direct"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn info_and_waveform() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let Some(lab) = Lab::new("info") else { return };
    lab.make("Album/a.flac", 440, &[("title", "Tone"), ("artist", "Lab"), ("composer", "Someone")]);
    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Test", &lab.music, "music").unwrap();
    lab.scan(false);
    let (_, app) = signed_in(conn, aoede::config::Config::for_tests(lab.dir.clone()));
    let get = |uri: String| {
        let app = app.clone();
        async move {
            let res = app.oneshot(Request::get(uri).header("host", "localhost").body(Body::empty()).unwrap()).await.unwrap();
            let status = res.status();
            let headers = res.headers().clone();
            (status, headers, res.into_body().collect().await.unwrap().to_bytes())
        }
    };
    let id = lab.id_of("Album/a.flac").unwrap();
    let (status, _, body) = get(format!("/api/tracks/{id}/info")).await;
    assert_eq!(status, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!((v["track"]["title"].as_str(), v["track"]["composer"].as_str()), (Some("Tone"), Some("Someone")));
    assert_eq!(v["file"]["file_name"], "a.flac");
    assert!(v["file"]["full_path"].as_str().unwrap().ends_with("/Album/a.flac"));
    assert_eq!(v["file"]["exists"], true);
    assert_eq!(v["file"]["probe"]["streams"][0]["codec_name"], "flac");
    assert_eq!(get("/api/tracks/999999/info".into()).await.0, StatusCode::NOT_FOUND);

    let (status, h, wave) = get(format!("/api/wave/{id}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(wave.len(), aoede::wave::BARS);
    assert_eq!(wave.iter().max(), Some(&255));
    // Cached: the same answer, and "not modified" for a browser that has it.
    assert_eq!(get(format!("/api/wave/{id}")).await.2, wave);
    let res = app
        .clone()
        .oneshot(Request::get(format!("/api/wave/{id}")).header("host", "localhost").header("if-none-match", h["etag"].clone()).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_MODIFIED);
}

#[test]
fn scans_work_out_waveforms_when_switched_on() {
    let Some(lab) = Lab::new("waves") else { return };
    lab.make("a.mp3", 440, &[("title", "One")]);
    lab.make("b.flac", 550, &[("title", "Two")]);
    let conn = db::open(&lab.db()).unwrap();
    let lib = library::add(&conn, "Test", &lab.music, "music").unwrap();
    let count = |c: &rusqlite::Connection| c.query_row("SELECT count(*) FROM waves", [], |r| r.get::<_, i64>(0)).unwrap();

    // Off (the default): the scan reads tags only.
    lab.scan(false);
    assert_eq!(count(&conn), 0);

    // On: every song gets one, kept with the file's time.
    assert!(library::set_waveforms(&conn, lib.id, true).unwrap());
    let scanner = aoede::scan::Scanner::default();
    scanner.run(&lab.db(), &lab.dir, &[], false).unwrap();
    let p = scanner.progress.lock().clone();
    assert_eq!((p.waves_total, p.waves_done, p.waves_failed), (2, 2, 0));
    assert_eq!(count(&conn), 2);
    let id = lab.id_of("a.mp3").unwrap();
    let w = aoede::wave::stored(&conn, id).unwrap().unwrap();
    assert_eq!(w.bars.as_ref().map(Vec::len), Some(aoede::wave::BARS));

    // Nothing left to do on the next scan.
    scanner.run(&lab.db(), &lab.dir, &[], false).unwrap();
    assert_eq!(scanner.progress.lock().waves_total, 0);
}

/// The whole router, with every request signed in and sent as Aoede's page
/// sends it.
fn signed_in(conn: rusqlite::Connection, cfg: aoede::config::Config) -> (aoede::State, axum::Router) {
    let token = aoede::auth::start_session(&conn, 1, false, "127.0.0.1", "test").unwrap();
    let state = aoede::App::new(cfg, conn);
    let cookie = format!("{}={token}", aoede::auth::SESSION_COOKIE);
    let app = aoede::router(state.clone()).layer(axum::middleware::map_request(move |mut req: axum::http::Request<axum::body::Body>| {
        let cookie = cookie.clone();
        async move {
            let h = req.headers_mut();
            if !h.contains_key("cookie") {
                h.insert("cookie", cookie.parse().unwrap());
            }
            h.insert("x-aoede", "1".parse().unwrap());
            req
        }
    }));
    (state, app)
}

#[test]
fn plays_skips_ratings_and_loved() {
    use aoede::stats;
    let Some(lab) = Lab::new("stats") else { return };
    lab.make("a.mp3", 440, &[("title", "Short")]);
    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Test", &lab.music, "music").unwrap();
    lab.scan(false);
    let id = lab.id_of("a.mp3").unwrap();
    let row = |conn: &rusqlite::Connection| stats::of(conn, 1, id).unwrap();
    // The test song is 3 seconds long, so it counts after 1.

    // Under 2 seconds is not even kept.
    assert_eq!(stats::report(&conn, 1, id, None, 1, true, true).unwrap(), stats::Reported { play: None, counted: false });
    // A listen that reaches the rule counts once, however often it reports.
    let first = stats::report(&conn, 1, id, None, 2, false, false).unwrap();
    assert!(first.counted);
    stats::report(&conn, 1, id, first.play, 3, true, false).unwrap();
    assert_eq!((row(&conn).plays, row(&conn).recent.len()), (1, 1));
    // Nonsense lengths are cut to the song's length.
    stats::report(&conn, 1, id, None, 99_999, true, false).unwrap();
    let s = row(&conn);
    assert_eq!(s.plays, 2);
    assert_eq!(s.recent.iter().map(|r| r.1).max(), Some(8), "3 s song + 5 s slack");
    assert!(s.last_played.is_some());
    // Unknown songs are refused.
    assert!(stats::report(&conn, 1, 999_999, None, 10, true, false).is_err());

    // Rating and loving; neither touches play counts.
    assert_eq!(stats::rate(&conn, 1, &[id, 999_999], 4).unwrap(), 1);
    assert!(stats::rate(&conn, 1, &[id], 6).is_err());
    stats::star(&conn, 1, &[id], true).unwrap();
    let loved_at = row(&conn).starred.unwrap();
    stats::star(&conn, 1, &[id], true).unwrap();
    assert_eq!(row(&conn).starred, Some(loved_at), "loving again keeps the first date");
    let page = aoede::browse::tracks(&conn, &yours(), "plays", true, 0, 10).unwrap();
    let r = &page.rows[0];
    assert_eq!((r.rating, r.starred, r.plays), (Some(4), true, 2));
    // Someone else in the house has their own: none of this shows for them,
    // and what they do leaves the first person's alone.
    let other = aoede::users::create(&conn, "Other", None, false, false, false).unwrap().id;
    let theirs = aoede::browse::Filter { user: other, ..yours() };
    let r = aoede::browse::tracks(&conn, &theirs, "plays", true, 0, 10).unwrap().rows.remove(0);
    assert_eq!((r.rating, r.starred, r.plays), (None, false, 0));
    stats::rate(&conn, other, &[id], 1).unwrap();
    stats::report(&conn, other, id, None, 3, true, false).unwrap();
    assert_eq!((stats::of(&conn, other, id).unwrap().plays, stats::of(&conn, other, id).unwrap().rating), (1, Some(1)));
    assert_eq!((row(&conn).plays, row(&conn).rating, row(&conn).recent.len()), (2, Some(4), 2));
    // Smart playlists read their owner's ratings.
    let rules: aoede::playlists::Rules = serde_json::from_str(r#"{"rules": [{"field": "rating", "op": "is", "value": 4}]}"#).unwrap();
    assert_eq!(aoede::playlists::check_rules(&conn, 1, &rules).unwrap(), 1);
    assert_eq!(aoede::playlists::check_rules(&conn, other, &rules).unwrap(), 0);
    stats::rate(&conn, 1, &[id], 0).unwrap();
    stats::star(&conn, 1, &[id], false).unwrap();
    let s = row(&conn);
    assert_eq!((s.rating, s.starred, s.plays), (None, None, 2));

    // A rescan, even a full one, keeps all of it.
    drop(conn);
    lab.scan(true);
    let conn = db::open(&lab.db()).unwrap();
    assert_eq!(row(&conn).plays, 2);
}

#[test]
fn skips_count_only_early_moves_on() {
    use aoede::stats;
    let Some(lab) = Lab::new("skips") else { return };
    lab.make_long("long.mp3", 60);
    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Test", &lab.music, "music").unwrap();
    lab.scan(false);
    let id = lab.id_of("long.mp3").unwrap();
    stats::report(&conn, 1, id, None, 5, true, true).unwrap();
    stats::report(&conn, 1, id, None, 25, true, true).unwrap();
    stats::report(&conn, 1, id, None, 5, true, false).unwrap();
    let s = stats::of(&conn, 1, id).unwrap();
    assert_eq!((s.skips, s.plays, s.recent.len()), (1, 0, 3), "only a hand skip in the first 20 s is a skip");
}

#[test]
fn playlists_folders_smart_rules_and_m3u() {
    use aoede::browse::{self, Filter};
    use aoede::playlists::{self, Kind, Rules};
    let Some(lab) = Lab::new("playlists") else { return };
    lab.make("Pop/a.mp3", 300, &[("title", "Alpha"), ("artist", "Ann"), ("genre", "Pop"), ("date", "1985")]);
    lab.make("Pop/b.mp3", 350, &[("title", "Bravo"), ("artist", "Ben"), ("genre", "Pop"), ("date", "1999")]);
    lab.make("Rock/c.mp3", 400, &[("title", "Charlie 100%"), ("artist", "Cat"), ("genre", "Rock"), ("date", "2010")]);
    lab.make("Rock/d.mp3", 450, &[("title", "Delta_x"), ("artist", "Dan"), ("genre", "Rock")]);
    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Test", &lab.music, "music").unwrap();
    lab.scan(false);
    let [a, b, c, d] = ["Pop/a.mp3", "Pop/b.mp3", "Rock/c.mp3", "Rock/d.mp3"].map(|p| lab.id_of(p).unwrap());

    // The starters exist, and a fresh library has nothing in most of them.
    let all = playlists::list(&conn, 1).unwrap();
    let never = all.iter().find(|p| p.name == "Never played").unwrap();
    assert_eq!((never.kind, never.count), (Kind::Smart, 4));

    // Mixes and Unfinished are built in; Unfinished keeps to Mixes. A
    // built-in playlist hides from the sidebar and gets its rules back.
    let mixes = all.iter().find(|p| p.starter.as_deref() == Some("mixes")).unwrap();
    assert_eq!((mixes.name.as_str(), mixes.count), ("Mixes", 0));
    let unfinished = all.iter().find(|p| p.starter.as_deref() == Some("unfinished")).unwrap();
    assert!(serde_json::to_string(&unfinished.rules).unwrap().contains(&format!("\"value\":{}", mixes.id)), "{:?}", unfinished.rules);
    let five = all.iter().find(|p| p.name == "Five stars").unwrap();
    let mine: playlists::Rules = serde_json::from_str(r#"{"rules": [{"field": "rating", "op": "gt", "value": 2}]}"#).unwrap();
    let change = |rules, hidden| playlists::Change { name: None, parent: None, rules, hidden };
    playlists::change(&conn, five.id, &change(Some(mine), Some(true))).unwrap();
    let now = playlists::list(&conn, 1).unwrap().into_iter().find(|p| p.id == five.id).unwrap();
    assert!(now.hidden);
    assert!(serde_json::to_string(&now.rules).unwrap().contains("\"gt\""));
    playlists::reset(&conn, five.id).unwrap();
    let back = playlists::list(&conn, 1).unwrap().into_iter().find(|p| p.id == five.id).unwrap();
    assert!(serde_json::to_string(&back.rules).unwrap().contains("\"value\":5") && back.hidden, "{:?}", back.rules);
    playlists::change(&conn, five.id, &change(None, Some(false))).unwrap();
    assert!(playlists::reset(&conn, playlists::create(&conn, 1, "Mine", Kind::Smart, None, None).unwrap()).is_err(), "only built-in ones go back");

    // What a view of a playlist shows, in its own order.
    let shown = |conn: &rusqlite::Connection, id: i64, sort: &str| {
        let filter = Filter {
            members: Some(playlists::members(conn, id).unwrap()),
            list: (playlists::get(conn, id).unwrap().unwrap().1 == Kind::List).then_some(id),
            ..yours()
        };
        browse::ids(conn, &filter, sort, false).unwrap()
    };

    // A plain playlist: order kept, a song once, moves and removals.
    let gym = playlists::create(&conn, 1, "Gym", Kind::List, None, None).unwrap();
    assert_eq!(playlists::add(&conn, gym, &[c, a, c], None).unwrap(), playlists::Added { added: 2, already: 1 });
    playlists::add(&conn, gym, &[b, a], Some(1)).unwrap();
    assert_eq!(shown(&conn, gym, "position"), [c, b, a]);
    playlists::reorder(&conn, gym, &[a], 0).unwrap();
    assert_eq!(shown(&conn, gym, "position"), [a, c, b]);
    playlists::reorder(&conn, gym, &[a], 99).unwrap();
    assert_eq!(shown(&conn, gym, "position"), [c, b, a]);
    playlists::reorder(&conn, gym, &[c, a], 2).unwrap();
    assert_eq!(shown(&conn, gym, "position"), [b, c, a], "moved songs keep their order");
    assert_eq!(shown(&conn, gym, "title"), [a, b, c], "and the view can sort it any way");
    playlists::remove(&conn, gym, &[c]).unwrap();
    assert_eq!(shown(&conn, gym, "position"), [b, a]);

    // A folder holds the songs of what is in it; deleting it keeps them.
    let folder = playlists::create(&conn, 1, "Sport", Kind::Folder, None, None).unwrap();
    let run = playlists::create(&conn, 1, "Run", Kind::List, Some(folder), None).unwrap();
    playlists::add(&conn, run, &[d], None).unwrap();
    playlists::change(&conn, gym, &serde_json::from_str(&format!(r#"{{"parent": {folder}}}"#)).unwrap()).unwrap();
    let mut in_folder = shown(&conn, folder, "title");
    in_folder.sort_unstable();
    let mut expected = vec![a, b, d];
    expected.sort_unstable();
    assert_eq!(in_folder, expected);
    assert!(playlists::add(&conn, folder, &[a], None).is_err(), "songs go in plain playlists only");
    assert!(playlists::change(&conn, folder, &serde_json::from_str(&format!(r#"{{"parent": {folder}}}"#)).unwrap()).is_err());
    playlists::change(&conn, gym, &serde_json::from_str(r#"{"parent": null}"#).unwrap()).unwrap();
    assert_eq!(playlists::get(&conn, gym).unwrap().unwrap().2, None, "null takes it out of the folder");

    // Smart rules: text, numbers, dates, nested groups, other playlists.
    let rules = |json: &str| -> Rules { serde_json::from_str(json).unwrap() };
    let count = |json: &str| playlists::check_rules(&conn, 1, &rules(json)).unwrap();
    assert_eq!(count(r#"{"rules": [{"field": "genre", "op": "is", "value": "pop"}]}"#), 2);
    assert_eq!(count(r#"{"rules": [{"field": "title", "op": "contains", "value": "100%"}]}"#), 1, "% is not a wildcard");
    assert_eq!(count(r#"{"rules": [{"field": "title", "op": "contains", "value": "_"}]}"#), 1, "nor is _");
    assert_eq!(count(r#"{"rules": [{"field": "year", "op": "between", "value": 2000, "value2": 1980}]}"#), 2);
    assert_eq!(count(r#"{"rules": [{"field": "year", "op": "is_not", "value": 1985}]}"#), 3, "a song without a year is not 1985");
    assert_eq!(count(r#"{"rules": [{"field": "added", "op": "in_last", "value": 1, "value2": "days"}]}"#), 4);
    assert_eq!(count(r#"{"rules": [{"field": "last_played", "op": "not_in_last", "value": 1, "value2": "days"}]}"#), 4, "never played counts as not lately");
    assert_eq!(count(r#"{"rules": [{"field": "added", "op": "before", "value": "2000-01-01"}]}"#), 0);
    assert_eq!(
        count(r#"{"match": "any", "rules": [{"field": "artist", "op": "starts", "value": "a"},
                   {"rules": [{"field": "genre", "op": "is", "value": "Rock"}, {"field": "year", "op": "gt", "value": 2000}]}]}"#),
        2,
        "Ann, or rock after 2000 (Cat)"
    );
    assert_eq!(count(&format!(r#"{{"rules": [{{"field": "playlist", "op": "is_not", "value": {gym}}}]}}"#)), 2);
    assert!(playlists::check_rules(&conn, 1, &rules(r#"{"rules": [{"field": "nonsense", "op": "is", "value": 1}]}"#)).is_err());
    assert!(playlists::check_rules(&conn, 1, &rules(r#"{"rules": [{"field": "year", "op": "contains", "value": 1}]}"#)).is_err());

    // Limits: songs by an order, time, and a random pick that holds still.
    assert_eq!(count(r#"{"limit": {"count": 2, "unit": "songs", "by": "title"}}"#), 2);
    assert_eq!(count(r#"{"limit": {"count": 0.12, "unit": "minutes", "by": "title"}}"#), 2, "two 3-second songs (a little over, with MP3 padding) fit in 7.2 s");
    let random = playlists::create(&conn, 1, "Two at random", Kind::Smart, None, Some(&rules(r#"{"limit": {"count": 2, "unit": "songs", "by": "random"}, "seed": 7}"#))).unwrap();
    assert_eq!(shown(&conn, random, "title"), shown(&conn, random, "title"));
    // Loved and played.
    aoede::stats::star(&conn, 1, &[c], true).unwrap();
    aoede::stats::report(&conn, 1, d, None, 3, true, false).unwrap();
    assert_eq!(count(r#"{"rules": [{"field": "loved", "op": "is", "value": true}]}"#), 1);
    let top = playlists::list(&conn, 1).unwrap().into_iter().find(|p| p.name == "Top 25 most played").unwrap();
    assert_eq!(shown(&conn, top.id, "title"), [d]);

    // A smart playlist cannot include itself.
    let me = playlists::create(&conn, 1, "Me", Kind::Smart, None, None).unwrap();
    let selfish = format!(r#"{{"rules": [{{"rules": [{{"field": "playlist", "op": "is", "value": {me}}}]}}]}}"#);
    assert!(playlists::change(&conn, me, &serde_json::from_str(&format!(r#"{{"rules": {selfish}}}"#)).unwrap()).is_err());
    assert!(playlists::members(&conn, me).is_ok(), "the bad rules were not kept");

    // .m3u: Windows paths from another machine, matched by their tail.
    let m3u = "#EXTM3U\r\n#EXTINF:3,Ann - Alpha\r\nC:\\Old Music\\Pop\\a.mp3\r\n/elsewhere/Rock/d.mp3\r\nnot/here.mp3\r\n";
    let done = playlists::import_m3u(&conn, 1, "Old", m3u, None).unwrap();
    assert_eq!((done.added, done.missing), (2, vec!["not/here.mp3".to_string()]));
    assert_eq!(shown(&conn, done.id, "position"), [a, d]);
    let out = playlists::export_m3u(&conn, done.id).unwrap();
    assert!(out.starts_with("#EXTM3U\n#EXTINF:3,Ann - Alpha\n") && out.contains("/Rock/d.mp3"), "{out}");

    // Songs keep their place in playlists through a full rescan.
    drop(conn);
    lab.scan(true);
    let conn = db::open(&lab.db()).unwrap();
    assert_eq!(shown(&conn, gym, "position"), [b, a]);
    assert!(playlists::delete(&conn, folder).unwrap());
    assert_eq!(playlists::get(&conn, run).unwrap().unwrap().2, None, "what was in a deleted folder moves up");
}

#[test]
fn chapters_from_cue_sheets_and_files_and_resume() {
    use aoede::{chapters, stats};
    let Some(lab) = Lab::new("chapters") else { return };
    // A mix with a cue sheet in Windows-1252, naming the file in its FILE line.
    lab.make_long("Sets/Live set.mp3", 120);
    let cue = b"PERFORMER \"DJ Test\"\r\nTITLE \"Live set\"\r\nFILE \"Live set.mp3\" MP3\r\n  TRACK 01 AUDIO\r\n    TITLE \"Caf\xe9 opener\"\r\n    INDEX 01 00:00:00\r\n  TRACK 02 AUDIO\r\n    TITLE \"Peak\"\r\n    PERFORMER \"Guest\"\r\n    INDEX 01 01:00:00\r\n";
    std::fs::write(lab.music.join("Sets/Live set.cue"), cue).unwrap();
    // A 10-minute file with chapters inside it (MP4).
    let meta = lab.dir.join("chapters.txt");
    std::fs::write(&meta, ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=300000\ntitle=First half\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=300000\nEND=600000\ntitle=Second half\n").unwrap();
    let ok = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "anullsrc=r=8000:cl=mono:d=600", "-i"])
        .arg(&meta)
        .args(["-map_metadata", "1", "-map_chapters", "1", "-c:a", "aac", "-b:a", "16k"])
        .arg(lab.music.join("Sets/Inside.m4a"))
        .status()
        .unwrap()
        .success();
    assert!(ok);
    lab.make("Sets/short.mp3", 440, &[("title", "Short")]);
    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Mixes", &lab.music, "music").unwrap();
    let p = lab.scan(false);
    assert_eq!((p.chapters_checked, p.with_chapters), (3, 2));

    let set = lab.id_of("Sets/Live set.mp3").unwrap();
    let c = chapters::of(&conn, set).unwrap();
    assert_eq!(c.len(), 2);
    assert_eq!(c[0].title.as_deref(), Some("Café opener"));
    assert_eq!(c[0].performer.as_deref(), Some("DJ Test"));
    assert_eq!((c[1].start_ms, c[1].performer.as_deref()), (60_000, Some("Guest")));
    assert!(c[1].end_ms.unwrap() >= 119_000, "the last chapter ends with the song");
    let inside = lab.id_of("Sets/Inside.m4a").unwrap();
    let c = chapters::of(&conn, inside).unwrap();
    assert_eq!(c.iter().map(|c| (c.start_ms, c.title.clone().unwrap())).collect::<Vec<_>>(), vec![(0, "First half".into()), (300_000, "Second half".into())]);
    assert!(chapters::of(&conn, lab.id_of("Sets/short.mp3").unwrap()).unwrap().is_empty());

    // Nothing changed: nothing is looked at again.
    drop(conn);
    assert_eq!(lab.scan(false).chapters_checked, 0);
    // An edited cue sheet changes the folder: its songs are looked at again.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::remove_file(lab.music.join("Sets/Live set.cue")).unwrap();
    let p = lab.scan(false);
    assert!(p.chapters_checked >= 1);
    let conn = db::open(&lab.db()).unwrap();
    assert!(chapters::of(&conn, set).unwrap().is_empty(), "the cue sheet's chapters went with it");

    // Resume: a 10-minute song in a music library does not; in a mixes
    // library it does.
    assert!(!stats::resumes(&conn, inside).unwrap());
    assert_eq!(stats::remember(&conn, 1, inside, 100_000).unwrap(), None);
    conn.execute("UPDATE libraries SET kind = 'mixes'", []).unwrap();
    assert!(stats::resumes(&conn, inside).unwrap());
    assert_eq!(stats::remember(&conn, 1, inside, 100_000).unwrap(), Some(100_000));
    assert_eq!(stats::resume_point(&conn, 1, inside).unwrap(), Some(100_000));
    let unfinished = aoede::playlists::list(&conn, 1).unwrap().into_iter().find(|p| p.name == "Unfinished").unwrap();
    let f = aoede::browse::Filter { members: Some(aoede::playlists::members(&conn, unfinished.id).unwrap()), ..yours() };
    assert_eq!(aoede::browse::ids(&conn, &f, "title", false).unwrap(), vec![inside]);
    // Near the start or the end forgets it.
    assert_eq!(stats::remember(&conn, 1, inside, 590_000).unwrap(), None);
    assert_eq!(stats::resume_point(&conn, 1, inside).unwrap(), None);
    assert_eq!(stats::remember(&conn, 1, inside, 5_000).unwrap(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn uploads_plans_and_never_overwriting() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use std::os::unix::fs::PermissionsExt;
    use tower::ServiceExt;

    let Some(lab) = Lab::new("adding") else { return };
    // Uploads are made in a folder outside the library.
    let outside = Lab { dir: lab.dir.join("out"), music: lab.dir.join("out") };
    outside.make("Set/DJ Test - Dawn.mp3", 500, &[("title", "Dawn"), ("artist", "DJ Test"), ("album", "Live"), ("date", "2021"), ("track", "1")]);
    let cue = b"FILE \"DJ Test - Dawn.mp3\" MP3\n  TRACK 01 AUDIO\n    TITLE \"One\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Two\"\n    INDEX 01 00:01:00\n";
    std::fs::write(outside.music.join("Set/DJ Test - Dawn.cue"), cue).unwrap();
    lab.make("Old/a.mp3", 300, &[("title", "Already here"), ("artist", "Ann")]);
    let conn = db::open(&lab.db()).unwrap();
    let lib = library::add(&conn, "Music", &lab.music, "music").unwrap();
    lab.scan(false);
    let (_, app) = signed_in(conn, aoede::config::Config::for_tests(lab.dir.clone()));
    let send = |method: &'static str, uri: String, body: Vec<u8>| {
        let app = app.clone();
        async move {
            let req = Request::builder()
                .method(method)
                .uri(uri)
                .header("host", "localhost")
                .header("origin", "http://localhost")
                .header("content-type", "application/json")
                .header("content-length", body.len())
                .body(Body::from(body))
                .unwrap();
            let res = app.oneshot(req).await.unwrap();
            let status = res.status();
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null))
        }
    };
    let upload = |name: &str, bytes: Vec<u8>| send("POST", format!("/api/inbox?batch=b1&name={}", name.replace(' ', "%20")), bytes);

    // Uploads: music and its cue sheet; other files are refused.
    let mix = std::fs::read(outside.music.join("Set/DJ Test - Dawn.mp3")).unwrap();
    let (s, first) = upload("Set/DJ Test - Dawn.mp3", mix.clone()).await;
    assert_eq!(s, StatusCode::CREATED, "{first}");
    assert_eq!(first["meta"]["title"], "Dawn");
    let (s, sheet) = upload("Set/DJ Test - Dawn.cue", cue.to_vec()).await;
    assert_eq!(s, StatusCode::CREATED, "{sheet}");
    assert_eq!(upload("Set/notes.txt", b"hi".to_vec()).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(upload("../escape.mp3", b"x".to_vec()).await.0, StatusCode::BAD_REQUEST);
    let (mix_id, cue_id) = (first["id"].as_i64().unwrap(), sheet["id"].as_i64().unwrap());
    // The same bytes as a song in the library: marked as a duplicate.
    let here = std::fs::read(lab.music.join("Old/a.mp3")).unwrap();
    let (_, copy) = upload("a copy.mp3", here).await;
    let dup_id = copy["id"].as_i64().unwrap();

    // No library chosen yet: no plan, and nothing is written.
    let (s, p) = send("POST", "/api/plans".into(), json!({ "ids": [mix_id, cue_id] }).to_string().into_bytes()).await;
    assert_eq!(s, StatusCode::CONFLICT, "{p}");
    assert!(p["problems"][0]["problem"].as_str().unwrap().contains("library"));
    let (s, _) = send("PUT", "/api/inbox/place".into(), json!({ "ids": [mix_id, cue_id, dup_id], "library_id": lib.id }).to_string().into_bytes()).await;
    assert_eq!(s, StatusCode::OK);
    let (_, inbox) = send("GET", "/api/inbox".into(), vec![]).await;
    let item = |id: i64| inbox["items"].as_array().unwrap().iter().find(|i| i["id"] == id).unwrap().clone();
    assert_eq!(item(mix_id)["proposed"], "DJ Test/2021 - Live/01 Dawn.mp3");
    assert_eq!(item(cue_id)["proposed"], "DJ Test/2021 - Live/01 Dawn.cue", "a cue sheet follows its mix and takes its name");
    assert_eq!(item(dup_id)["duplicate"]["exact"], true);
    assert_eq!(item(dup_id)["duplicate"]["path"], "Old/a.mp3");
    assert_eq!(inbox["libraries"][0]["writable"]["ok"], true);

    // A path that is taken is refused at planning, and never overwritten.
    let (s, _) = send("PUT", "/api/inbox/place".into(), json!({ "ids": [dup_id], "target": "Old/a.mp3" }).to_string().into_bytes()).await;
    assert_eq!(s, StatusCode::OK);
    let (s, p) = send("POST", "/api/plans".into(), json!({ "ids": [dup_id] }).to_string().into_bytes()).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert!(p["problems"][0]["problem"].as_str().unwrap().contains("never overwritten"), "{p}");
    // Paths that leave the library, or change the extension, are refused.
    assert_eq!(send("PUT", "/api/inbox/place".into(), json!({ "ids": [dup_id], "target": "../x.mp3" }).to_string().into_bytes()).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(send("PUT", "/api/inbox/place".into(), json!({ "ids": [dup_id], "target": "x.flac" }).to_string().into_bytes()).await.0, StatusCode::BAD_REQUEST);

    // Plan, then apply.
    let (s, plan) = send("POST", "/api/plans".into(), json!({ "ids": [cue_id, mix_id] }).to_string().into_bytes()).await;
    assert_eq!(s, StatusCode::CREATED, "{plan}");
    assert_eq!(plan["steps"][0]["name"], "Set/DJ Test - Dawn.mp3", "music first");
    assert!(!lab.music.join("DJ Test").exists(), "planning writes nothing");
    let id = plan["id"].as_i64().unwrap();
    assert_eq!(send("POST", format!("/api/plans/{id}/apply"), vec![]).await.0, StatusCode::ACCEPTED);
    assert_eq!(send("POST", format!("/api/plans/{id}/apply"), vec![]).await.0, StatusCode::CONFLICT, "only once");
    let mut done = Value::Null;
    for _ in 0..100 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        done = send("GET", format!("/api/plans/{id}"), vec![]).await.1;
        if done["status"] != "applying" {
            break;
        }
    }
    assert_eq!(done["status"], "done", "{done}");
    assert_eq!(std::fs::read(lab.music.join("DJ Test/2021 - Live/01 Dawn.mp3")).unwrap(), mix);
    // Indexed without a scan, chapters and all; the uploads are gone.
    let conn = db::open(&lab.db()).unwrap();
    let track = lab.id_of("DJ Test/2021 - Live/01 Dawn.mp3").expect("indexed");
    assert_eq!(aoede::chapters::of(&conn, track).unwrap().len(), 2);
    let (_, inbox) = send("GET", "/api/inbox".into(), vec![]).await;
    assert_eq!(inbox["items"].as_array().unwrap().len(), 1, "only the duplicate is left");
    let (_, log) = send("GET", "/api/changes".into(), vec![]).await;
    let ops: Vec<&str> = log.as_array().unwrap().iter().map(|l| l["op"].as_str().unwrap()).collect();
    assert_eq!(ops.iter().filter(|o| **o == "add").count(), 2);
    assert!(ops.contains(&"folder"));
    let names: Vec<String> = std::fs::read_dir(lab.music.join("DJ Test/2021 - Live")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.len(), 2, "no temporary files left: {names:?}");
    // A rescan finds nothing new: the folder was indexed as a scan would.
    drop(conn);
    let p = lab.scan(false);
    assert_eq!((p.added, p.updated, p.missing), (0, 0, 0));

    // A library Aoede may not write to: said plainly, and no plan.
    if rustix::process::geteuid().as_raw() != 0 {
        std::fs::set_permissions(&lab.music, std::fs::Permissions::from_mode(0o555)).unwrap();
        send("PUT", "/api/inbox/place".into(), json!({ "ids": [dup_id], "target": "" }).to_string().into_bytes()).await;
        let (_, inbox) = send("GET", "/api/inbox".into(), vec![]).await;
        assert_eq!(inbox["libraries"][0]["writable"]["ok"], false);
        let (s, p) = send("POST", "/api/plans".into(), json!({ "ids": [dup_id] }).to_string().into_bytes()).await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert!(p["problems"][0]["problem"].as_str().unwrap().contains("may not write"), "{p}");
        std::fs::set_permissions(&lab.music, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn library_health_finds_damage_duplicates_and_leftovers() {
    use aoede::{changes, health, playlists, stats};
    let Some(lab) = Lab::new("health") else { return };
    lab.make_long("Good/song.mp3", 40);
    // Damage in the middle, and a file cut short.
    std::fs::copy(lab.music.join("Good/song.mp3"), lab.music.join("song-bad.mp3")).unwrap();
    {
        use std::io::{Seek, SeekFrom, Write};
        let mut f = std::fs::OpenOptions::new().write(true).open(lab.music.join("song-bad.mp3")).unwrap();
        f.seek(SeekFrom::Start(20_000)).unwrap();
        f.write_all(&[0xff; 4000]).unwrap();
        f.write_all(&(0..=255u8).cycle().take(8000).collect::<Vec<_>>()).unwrap();
    }
    let flac = lab.music.join("Good/long.flac");
    assert!(Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=300:duration=30"]).arg(&flac).status().unwrap().success());
    let bytes = std::fs::read(&flac).unwrap();
    std::fs::write(lab.music.join("cut.flac"), &bytes[..bytes.len() / 2]).unwrap();
    // An exact copy, and the same song in another file.
    std::fs::create_dir_all(lab.music.join("Copies")).unwrap();
    std::fs::copy(lab.music.join("Good/song.mp3"), lab.music.join("Copies/song.mp3")).unwrap();
    lab.make("A/1.mp3", 300, &[("title", "Yesterday"), ("artist", "The Beatles"), ("album", "Help"), ("date", "1965"), ("track", "1")]);
    lab.make("A/2.mp3", 310, &[("title", "Help"), ("artist", "Beatles"), ("album", "Help"), ("date", "1966"), ("track", "2")]);
    lab.make("B/x.mp3", 320, &[("title", "Yesterday"), ("artist", "The Beatles")]);
    lab.make("Gone/g.mp3", 330, &[("title", "Soon gone")]);
    std::fs::write(lab.music.join("A/desktop.ini"), b"[x]").unwrap();
    std::fs::write(lab.music.join("A/Help.zip"), b"PK").unwrap();
    std::fs::write(lab.music.join("A/cover.jpg"), b"jpg").unwrap();
    let conn = db::open(&lab.db()).unwrap();
    let lib = library::add(&conn, "Music", &lab.music, "music").unwrap();
    lab.scan(false);
    std::fs::remove_file(lab.music.join("Gone/g.mp3")).unwrap();
    std::fs::remove_dir(lab.music.join("Gone")).unwrap();
    lab.scan(false);

    // The damage check.
    let checker = health::Checker::default();
    assert!(checker.claim());
    assert!(!checker.claim(), "one at a time");
    checker.run(&lab.db(), &[], false);
    let progress = checker.progress.lock().clone();
    assert_eq!((progress.running, progress.error.clone()), (false, None));
    let r = health::report(&conn, None, &[]).unwrap();
    let damaged: Vec<&str> = r.damaged.items.iter().map(|s| s.path.as_str()).collect();
    assert!(damaged.contains(&"song-bad.mp3"), "{damaged:?}");
    assert!(damaged.contains(&"cut.flac"), "{damaged:?}");
    assert_eq!(damaged.len(), 2, "{:?}", r.damaged.items);
    assert_eq!(r.checked, r.songs);
    // A hidden library is left out, unless asked for by itself.
    let only: i64 = conn.query_row("SELECT id FROM libraries LIMIT 1", [], |r| r.get(0)).unwrap();
    let without = health::report(&conn, None, &[only]).unwrap();
    assert_eq!((without.songs, without.damaged.items.len()), (0, 0), "its songs and problems are left out");
    let asked = health::report(&conn, Some(only), &[only]).unwrap();
    assert_eq!(asked.damaged.items.len(), 2, "asked for by itself, it is all there");
    // The same pass measured loudness, for volume levelling.
    let one = aoede::levels::of(&conn, lab.id_of("A/1.mp3").unwrap()).unwrap();
    assert_eq!(one.source, Some("measured"));
    let (gain, peak) = (one.track.unwrap(), one.track_peak.unwrap());
    assert!(gain > 0.0 && gain < 40.0 && peak > 0.0 && peak <= 1.2, "a quiet tone is turned up: {one:?}");
    assert!(one.album.is_some(), "every song of the album was measured");
    // ReplayGain tags win over measuring.
    assert!(Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=500:duration=3",
        "-metadata", "REPLAYGAIN_TRACK_GAIN=-6.50 dB", "-metadata", "REPLAYGAIN_TRACK_PEAK=0.9"]).arg(lab.music.join("Tagged.mp3")).status().unwrap().success());
    drop(conn);
    lab.scan(false);
    let conn = db::open(&lab.db()).unwrap();
    let tagged = aoede::levels::of(&conn, lab.id_of("Tagged.mp3").unwrap()).unwrap();
    assert_eq!((tagged.source, tagged.track, tagged.track_peak), (Some("tags"), Some(-6.5), Some(0.9)), "{tagged:?}");
    assert!(checker.claim());
    checker.run(&lab.db(), &[], false);
    // Checked once: nothing to do the next time.
    assert!(checker.claim());
    checker.run(&lab.db(), &[], false);
    assert_eq!(checker.progress.lock().total, 0);

    // The report.
    let exact = r.duplicates.items.iter().find(|d| d.exact).expect("exact copies");
    let mut paths: Vec<&str> = exact.songs.iter().map(|s| s.path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(paths, ["Copies/song.mp3", "Good/song.mp3"]);
    assert!(r.duplicates.items.iter().any(|d| !d.exact && d.songs.iter().any(|s| s.path == "B/x.mp3")), "same artist, title, length");
    assert_eq!(r.missing.items.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(), ["Gone/g.mp3"]);
    let left: Vec<(&str, &str)> = r.leftovers.items.iter().map(|l| (l.path.as_str(), l.kind.as_str())).collect();
    assert_eq!(left, [("A/Help.zip", "archive"), ("A/desktop.ini", "junk")]);
    assert!(r.split_albums.items.iter().any(|g| g.what.contains("Help") && g.items.iter().any(|i| i.starts_with("year"))), "{:?}", r.split_albums.items);
    assert!(r.spellings.items.iter().any(|g| g.items.len() == 2 && g.items.iter().any(|i| i.starts_with("Beatles"))), "{:?}", r.spellings.items);

    // Trash one copy; its plays and playlist place go to the copy kept.
    let (copy, kept) = (lab.id_of("Copies/song.mp3").unwrap(), lab.id_of("Good/song.mp3").unwrap());
    stats::report(&conn, 1, copy, None, 40, true, false).unwrap();
    stats::rate(&conn, 1, &[copy], 5).unwrap();
    let list = playlists::create(&conn, 1, "Mine", playlists::Kind::List, None, None).unwrap();
    playlists::add(&conn, list, &[copy], None).unwrap();
    let plan = match changes::plan_trash(&conn, &[(copy, Some(kept))], &[(lib.id, "A/desktop.ini".into())]).unwrap() {
        Ok(p) => p,
        Err(problems) => panic!("{problems:?}"),
    };
    assert!(lab.music.join("Copies/song.mp3").exists(), "planning moves nothing");
    assert!(changes::claim(&conn, plan.id).unwrap());
    drop(conn);
    changes::apply(&lab.db(), &lab.dir, plan.id).unwrap();
    let conn = db::open(&lab.db()).unwrap();
    assert!(!lab.music.join("Copies/song.mp3").exists());
    assert!(lab.music.join(format!(".aoede-trash/plan-{}/Copies/song.mp3", plan.id)).exists(), "in the trash, not deleted");
    assert!(lab.music.join(format!(".aoede-trash/plan-{}/A/desktop.ini", plan.id)).exists());
    assert_eq!(lab.id_of("Copies/song.mp3"), None);

    // Manage › Trash lists it, and empties only what is in a trash folder.
    {
        let shared = parking_lot::Mutex::new(db::open(&lab.db()).unwrap());
        let bins = aoede::trash::list(&shared).unwrap();
        assert_eq!(bins.len(), 1, "{bins:?}");
        let batch = &bins[0].plans[0];
        assert_eq!((batch.plan, batch.what, batch.files), (Some(plan.id), "removed", 2));
        let trash = bins[0].path.clone();
        assert!(aoede::trash::empty(&shared, &lab.music, None).is_err(), "the library itself is not a trash folder");
        assert!(aoede::trash::empty(&shared, &trash, Some("../Copies")).is_err());
        assert!(aoede::trash::empty(&shared, &trash, Some("plan-999999")).is_err());
        let kept_copy = lab.music.join(".aoede-trash/keep-me.mp3");
        std::fs::write(&kept_copy, b"x").unwrap();
        assert_eq!(aoede::trash::empty(&shared, &trash, Some(&format!("plan-{}", plan.id))).unwrap(), 2);
        assert!(!lab.music.join(format!(".aoede-trash/plan-{}", plan.id)).exists() && kept_copy.exists(), "one batch only");
        assert_eq!(aoede::trash::empty(&shared, &trash, None).unwrap(), 1);
        assert!(trash.is_dir() && aoede::trash::list(&shared).unwrap().is_empty(), "the folder stays, empty");
    }
    let s = stats::of(&conn, 1, kept).unwrap();
    assert_eq!((s.plays, s.rating), (1, Some(5)));
    let f = aoede::browse::Filter { members: Some(playlists::members(&conn, list).unwrap()), ..Default::default() };
    assert_eq!(aoede::browse::ids(&conn, &f, "title", false).unwrap(), vec![kept]);
    let r = health::report(&conn, None, &[]).unwrap();
    assert_eq!(r.leftovers.items.len(), 1, "the trashed leftover is gone from the list");
    assert!(!r.duplicates.items.iter().any(|d| d.exact));
    // A rescan does not bring trashed files back (the trash is hidden).
    drop(conn);
    let p = lab.scan(false);
    assert_eq!(p.added, 0);

    // Forgetting missing songs, and only those.
    let conn = db::open(&lab.db()).unwrap();
    let gone = lab.id_of("Gone/g.mp3").unwrap();
    assert_eq!(health::forget_missing(&conn, &[gone, kept]).unwrap(), 1);
    assert_eq!(lab.id_of("Gone/g.mp3"), None);
    assert!(lab.id_of("Good/song.mp3").is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn backups_export_import_and_downloads_only_read() {
    use aoede::{backup, export, playlists, stats};
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let Some(lab) = Lab::new("keeping") else { return };
    lab.make("A/1.mp3", 440, &[("title", "One"), ("artist", "Band"), ("album", "First")]);
    lab.make("A/2.mp3", 550, &[("title", "Two"), ("artist", "Band"), ("album", "First")]);
    lab.make("B/3.mp3", 660, &[("title", "Three: the end?"), ("artist", "AC/DC")]);
    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Music", &lab.music, "music").unwrap();
    lab.scan(false);
    let (one, two, three) = (lab.id_of("A/1.mp3").unwrap(), lab.id_of("A/2.mp3").unwrap(), lab.id_of("B/3.mp3").unwrap());
    stats::rate(&conn, 1, &[one], 4).unwrap();
    stats::star(&conn, 1, &[three], true).unwrap();
    conn.execute("UPDATE user_tracks SET plays = 7, last_played = 1000 WHERE track_id = ?1", [one]).unwrap();
    let list = playlists::create(&conn, 1, "Run: fast", playlists::Kind::List, None, None).unwrap();
    playlists::add(&conn, list, &[three, one], None).unwrap();
    let smart_rules: playlists::Rules = serde_json::from_value(serde_json::json!({ "rules": [{ "field": "playlist", "op": "is", "value": list }] })).unwrap();
    playlists::create(&conn, 1, "From Run", playlists::Kind::Smart, None, Some(&smart_rules)).unwrap();

    // Backups: made, checked, listed; a restore puts one back and keeps the
    // database it replaced.
    let made = backup::make(&conn, &lab.dir, "manual").unwrap();
    assert_eq!(backup::check(&backup::dir(&lab.dir).join(&made.name)).unwrap(), db::SCHEMA_VERSION);
    assert_eq!(backup::list(&lab.dir).unwrap()[0].name, made.name);
    assert_eq!(backup::find(&lab.dir, "../aoede.db").unwrap(), None, "only backups by name");
    stats::rate(&conn, 1, &[two], 1).unwrap();
    drop(conn);
    backup::restore(&lab.dir, &lab.db(), &backup::dir(&lab.dir).join(&made.name)).unwrap();
    let conn = db::open(&lab.db()).unwrap();
    assert_eq!(stats::of(&conn, 1, two).unwrap().rating, None, "the rating made after the backup is gone");
    assert_eq!(stats::of(&conn, 1, one).unwrap().rating, Some(4));
    assert!(backup::list(&lab.dir).unwrap().iter().any(|b| b.kind == "before-restore"));
    assert!(backup::restore(&lab.dir, &lab.db(), &lab.music.join("A/1.mp3")).is_err(), "not a database");

    // Export, then a database rebuilt from scratch, with a song moved: the
    // import finds everything again.
    let ex = export::export(&conn, 1).unwrap();
    assert_eq!(ex.songs.len(), 2);
    let text = serde_json::to_string(&ex).unwrap();
    drop(conn);
    for f in ["aoede.db", "aoede.db-wal", "aoede.db-shm"] {
        let _ = std::fs::remove_file(lab.dir.join(f));
    }
    std::fs::create_dir_all(lab.music.join("Moved")).unwrap();
    std::fs::rename(lab.music.join("A/1.mp3"), lab.music.join("Moved/one.mp3")).unwrap();
    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Music", &lab.music, "music").unwrap();
    lab.scan(false);
    let ex: export::Export = serde_json::from_str(&text).unwrap();
    let done = export::import(&conn, 1, &ex).unwrap();
    assert_eq!((done.songs_matched, done.songs_missing, done.playlists_made, done.playlist_songs_missing), (2, 0, 2, 0), "{done:?}");
    let moved = lab.id_of("Moved/one.mp3").unwrap();
    let s = stats::of(&conn, 1, moved).unwrap();
    assert_eq!((s.rating, s.plays), (Some(4), 7), "found by its tags after moving");
    let again = export::import(&conn, 1, &ex).unwrap();
    assert_eq!((again.songs_changed, again.playlists_made), (0, 0), "importing twice changes nothing");
    let run = playlists::list(&conn, 1).unwrap().into_iter().find(|p| p.name == "Run: fast").unwrap();
    let from = playlists::list(&conn, 1).unwrap().into_iter().find(|p| p.name == "From Run").unwrap();
    assert_eq!(serde_json::to_value(from.rules.unwrap()).unwrap()["rules"][0]["value"], run.id, "the smart rule names the new playlist");

    // Downloads: a zip of the playlist in order, with a playlist file; the
    // music is only read.
    let before: Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> = ["B/3.mp3", "Moved/one.mp3"]
        .iter()
        .map(|p| {
            let path = lab.music.join(p);
            (path.clone(), std::fs::read(&path).unwrap(), std::fs::metadata(&path).unwrap().modified().unwrap())
        })
        .collect();
    let (_, app) = signed_in(conn, aoede::config::Config::for_tests(lab.dir.clone()));
    let get = |uri: String| {
        let app = app.clone();
        async move {
            let req = Request::builder().uri(uri).header("host", "localhost").body(Body::empty()).unwrap();
            let res = app.oneshot(req).await.unwrap();
            let (status, headers) = (res.status(), res.headers().clone());
            (status, headers, res.into_body().collect().await.unwrap().to_bytes())
        }
    };
    let (status, headers, zip) = get(format!("/api/playlists/{}/download", run.id)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers["content-disposition"].to_str().unwrap().contains("Run - fast.zip"), "{headers:?}");
    let saved = lab.dir.join("run.zip");
    std::fs::write(&saved, &zip).unwrap();
    let listing = Command::new("python3")
        .args(["-c", "import sys, zipfile; z = zipfile.ZipFile(sys.argv[1]); assert z.testzip() is None; print('\\n'.join(z.namelist())); print(z.read([n for n in z.namelist() if n.endswith('.m3u8')][0]).decode())"])
        .arg(&saved)
        .output()
        .unwrap();
    assert!(listing.status.success(), "{}", String::from_utf8_lossy(&listing.stderr));
    let listing = String::from_utf8(listing.stdout).unwrap();
    assert!(listing.contains("Run - fast/01 - AC-DC - Three - the end_.mp3\nRun - fast/02 - Band - One.mp3\nRun - fast/Run - fast.m3u8"), "{listing}");
    assert!(listing.contains("#EXTINF:3,Band - One\n02 - Band - One.mp3"), "{listing}");
    let (status, _, size) = get(format!("/api/playlists/{}/download/size", run.id)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&size).contains("\"songs\":2"));
    let (status, headers, file) = get(format!("/api/tracks/{moved}/download")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers["content-disposition"].to_str().unwrap().contains("Band - One.mp3"));
    assert_eq!(file.as_ref(), before[1].1.as_slice());
    for (path, bytes, mtime) in &before {
        assert_eq!(&std::fs::read(path).unwrap(), bytes, "{} unchanged", path.display());
        assert_eq!(&std::fs::metadata(path).unwrap().modified().unwrap(), mtime);
    }
    // Backups and the export over HTTP.
    let (status, _, list) = get("/api/backups".into()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&list).contains(&made.name));
    let (status, _, _) = get("/api/backups/..%2Faoede.db".into()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, headers, json) = get("/api/export".into()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers["content-disposition"].to_str().unwrap().contains("aoede-export-"));
    assert!(serde_json::from_slice::<export::Export>(&json).is_ok());
}

#[test]
fn restoring_a_file_copy_takes_its_write_ahead_log() {
    use aoede::backup;
    let Some(lab) = Lab::new("wal-copy") else { return };
    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Music", &lab.music, "music").unwrap();
    // Still open: the newest change is only in the write-ahead log.
    conn.execute("INSERT INTO settings (key, value) VALUES ('wal.test', 'newest')", []).unwrap();
    let dir = backup::dir(&lab.dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(lab.db(), dir.join("before-upgrade-2026-01-01-000000.db")).unwrap();
    std::fs::copy(lab.dir.join("aoede.db-wal"), dir.join("before-upgrade-2026-01-01-000000.db-wal")).unwrap();
    drop(conn);
    std::fs::remove_file(lab.db()).unwrap();
    let from = backup::find(&lab.dir, "before-upgrade-2026-01-01-000000.db").unwrap().unwrap();
    backup::restore(&lab.dir, &lab.db(), &from).unwrap();
    let conn = db::open(&lab.db()).unwrap();
    assert_eq!(db::setting(&conn, "wal.test").unwrap().as_deref(), Some("newest"));
}

/// A view as the first admin (who has every song's ratings in these tests).
fn yours() -> aoede::browse::Filter {
    aoede::browse::Filter { user: 1, ..aoede::browse::Filter::default() }
}

#[test]
fn a_library_pointed_at_another_folder_keeps_its_songs_there() {
    let Some(lab) = Lab::new("repoint") else { return };
    lab.make("Workout/01.mp3", 440, &[("title", "One")]);
    lab.make("Workout/02.mp3", 550, &[("title", "Two")]);
    lab.make("Rock/Band/03.mp3", 660, &[("title", "Three")]);
    let conn = db::open(&lab.db()).unwrap();
    let lib = library::add(&conn, "Workout", &lab.music.join("Workout"), "music").unwrap();
    lab.scan(false);
    let one = lab.id_of("01.mp3").unwrap();
    let two = lab.id_of("02.mp3").unwrap();
    aoede::stats::rate(&conn, 1, &[one], 4).unwrap();

    // The same file one is also in Rock; the Workout folder goes away; the
    // library now takes the whole share.
    std::fs::copy(lab.music.join("Workout/01.mp3"), lab.music.join("Rock/Band/01 One.mp3")).unwrap();
    mv(&lab.music.join("Workout"), &lab.dir.join("Evaluate/Workout"));
    let other = library::add(&conn, "Other", &lab.dir.join("Evaluate"), "music").unwrap();
    assert!(library::set_path(&conn, lib.id, &lab.dir.join("Evaluate/Workout")).is_err(), "inside another library: refused");
    assert!(library::set_path(&conn, lib.id, Path::new("relative/path")).is_err());
    let lib = library::set_path(&conn, lib.id, &lab.music).unwrap();
    assert_eq!(lib.path, lab.music.canonicalize().unwrap());
    let lib = library::rename(&conn, lib.id, "Music").unwrap();
    assert!(library::rename(&conn, lib.id, "other").is_err(), "names are unique, whatever the case");

    let p = lab.scan(false);
    // Added: 03 here, and the two Workout files in Other.
    assert_eq!((p.moved, p.added, p.missing), (1, 3, 1), "{p:?}");
    assert_eq!(lab.id_of("Rock/Band/01 One.mp3"), Some(one), "found again: the same song");
    assert_eq!(lab.field(one, "status"), "ok");
    assert_eq!(lab.field(two, "status"), "missing");
    let rating: i64 = conn.query_row("SELECT rating FROM user_tracks WHERE track_id = ?1", [one], |r| r.get(0)).unwrap();
    assert_eq!(rating, 4, "its rating came along");

    // Folders to choose from: hidden ones left out.
    std::fs::create_dir_all(lab.music.join(".trash")).unwrap();
    assert_eq!(library::subfolders(&lab.music).unwrap(), vec!["Rock".to_string()]);

    // Removed: its songs and what hangs on them go; the files stay.
    assert!(library::remove(&conn, lib.id).unwrap());
    assert!(!library::remove(&conn, lib.id).unwrap());
    let left: i64 = conn.query_row("SELECT count(*) FROM tracks WHERE library_id = ?1", [lib.id], |r| r.get(0)).unwrap();
    let rated: i64 = conn.query_row("SELECT count(*) FROM user_tracks", [], |r| r.get(0)).unwrap();
    assert_eq!((left, rated), (0, 0));
    assert!(lab.music.join("Rock/Band/01 One.mp3").exists());
    assert!(library::get(&conn, other.id).unwrap().is_some());
}

#[test]
fn editing_tags_writes_a_checked_copy_and_keeps_the_original() {
    use aoede::{changes, retag, stats};
    use serde_json::json;
    let Some(lab) = Lab::new("retag") else { return };
    lab.make("A/01.mp3", 440, &[("title", "One"), ("artist", "Band"), ("album", "First"), ("date", "1998"), ("genre", "Pop"), ("track", "1")]);
    lab.make("A/02.flac", 550, &[("title", "Two"), ("artist", "Band"), ("album", "First"), ("date", "1998")]);
    lab.make("A/03.m4a", 660, &[("title", "Three"), ("artist", "Band"), ("album", "First")]);
    lab.make("B/04.wma", 770, &[("title", "Four"), ("artist", "Band"), ("genre", "Xmas"), ("WM/Track", "3"), ("custom_thing", "kept")]);
    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Music", &lab.music, "music").unwrap();
    lab.scan(false);
    let ids: Vec<i64> = ["A/01.mp3", "A/02.flac", "A/03.m4a"].iter().map(|p| lab.id_of(p).unwrap()).collect();
    stats::rate(&conn, 1, &[ids[0]], 5).unwrap();
    let original = std::fs::read(lab.music.join("A/01.mp3")).unwrap();
    let sound = retag::audio_digest(&lab.music.join("A/01.mp3")).unwrap();
    let set = |v: serde_json::Value| v.as_object().unwrap().clone();
    let run = |plan: &changes::Plan| {
        let conn = db::open(&lab.db()).unwrap();
        assert!(changes::claim(&conn, plan.id).unwrap());
        changes::apply(&lab.db(), &lab.dir, plan.id)
    };

    // WMA: written by Aoede itself, only the header; the audio and the
    // other attributes stay. Undone like any other.
    let wma = lab.id_of("B/04.wma").unwrap();
    let wma_path = lab.music.join("B/04.wma");
    let wma_sound = retag::audio_digest(&wma_path).unwrap();
    let all = set(json!({ "title": "Vier", "album": "Fourth", "album_artist": "Band", "genre": "Christmas", "year": 1999, "track_no": 4,
        "track_total": 12, "disc_no": 1, "disc_total": 2, "compilation": true, "comment": "edited", "composer": "Someone",
        "mb_album_id": "b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d" }));
    let plan = retag::plan(&conn, &[(wma, all)]).unwrap().unwrap();
    run(&plan).unwrap();
    let m = aoede::tags::read(&wma_path).unwrap();
    assert_eq!(
        (m.title.as_deref(), m.artist.as_deref(), m.album.as_deref(), m.album_artist.as_deref(), m.genre.as_deref(), m.year),
        (Some("Vier"), Some("Band"), Some("Fourth"), Some("Band"), Some("Christmas"), Some(1999))
    );
    assert_eq!((m.track_no, m.track_total, m.disc_no, m.disc_total, m.compilation), (Some(4), Some(12), Some(1), Some(2), true));
    assert_eq!((m.comment.as_deref(), m.composer.as_deref(), m.mb_album_id.as_deref()), (Some("edited"), Some("Someone"), Some("b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d")));
    assert_eq!(retag::audio_digest(&wma_path).unwrap(), wma_sound, "the same audio");
    let probe = std::process::Command::new("ffprobe").args(["-v", "error", "-show_format", "-of", "json"]).arg(&wma_path).output().unwrap();
    let probe = String::from_utf8_lossy(&probe.stdout);
    assert!(probe.contains("\"custom_thing\": \"kept\"") && !probe.contains("WM/Track\""), "{probe}");
    assert!(lab.music.join(format!(".aoede-trash/plan-{}/B/04.wma", plan.id)).exists());
    let plan = retag::plan(&conn, &[(wma, set(json!({ "genre": "", "disc_total": null })))]).unwrap().unwrap();
    run(&plan).unwrap();
    let m = aoede::tags::read(&wma_path).unwrap();
    assert_eq!((m.genre, m.disc_no, m.disc_total), (None, Some(1), None), "emptied fields are taken out");
    run(&retag::plan_undo(&conn, plan.id).unwrap().unwrap()).unwrap();
    assert_eq!(aoede::tags::read(&wma_path).unwrap().genre.as_deref(), Some("Christmas"), "undone");
    assert_eq!(retag::audio_digest(&wma_path).unwrap(), wma_sound);
    // Nothing that would change: refused.
    assert!(retag::plan(&conn, &[(ids[0], set(json!({ "title": "One" })))]).is_err());

    // The album's details for all three, and a title for the first.
    let album = set(json!({ "album": "First (Remastered)", "year": 2001, "genre": "" , "album_artist": "Band" }));
    let mut first = album.clone();
    first.insert("title".into(), json!("One, Again"));
    let edits = vec![(ids[0], first), (ids[1], album.clone()), (ids[2], album)];
    let plan = retag::plan(&conn, &edits).unwrap().unwrap();
    assert_eq!(plan.steps.len(), 3);
    assert_eq!(plan.steps[0].edit.as_ref().unwrap()["before"]["title"], "One");
    assert_eq!(std::fs::read(lab.music.join("A/01.mp3")).unwrap(), original, "planning writes nothing");
    run(&plan).unwrap();

    for (id, path) in ids.iter().zip(["A/01.mp3", "A/02.flac", "A/03.m4a"]) {
        let m = aoede::tags::read(&lab.music.join(path)).unwrap();
        assert_eq!((m.album.as_deref(), m.year, m.genre.as_deref(), m.album_artist.as_deref()), (Some("First (Remastered)"), Some(2001), None, Some("Band")), "{path}");
        assert_eq!(lab.id_of(path), Some(*id), "the same song");
        assert_eq!(lab.field(*id, "album"), "First (Remastered)", "indexed straight away");
        let kept = lab.music.join(format!(".aoede-trash/plan-{}/{path}", plan.id));
        assert!(kept.exists(), "the original kept: {path}");
    }
    assert_eq!(aoede::tags::read(&lab.music.join("A/01.mp3")).unwrap().title.as_deref(), Some("One, Again"));
    assert_eq!(std::fs::read(lab.music.join(format!(".aoede-trash/plan-{}/A/01.mp3", plan.id))).unwrap(), original, "the original, unchanged");
    assert_eq!(retag::audio_digest(&lab.music.join("A/01.mp3")).unwrap(), sound, "the same audio");
    let rating: i64 = conn.query_row("SELECT rating FROM user_tracks WHERE track_id = ?1", [ids[0]], |r| r.get(0)).unwrap();
    assert_eq!(rating, 5, "its rating stays");
    let log = changes::history(&conn, 10).unwrap();
    assert!(log.iter().any(|l| l.op == "retag" && l.detail.contains("Title: “One” → “One, Again”") && l.detail.contains("original is kept")), "{log:?}");
    assert!(!std::fs::read_dir(lab.music.join("A")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".aoede-part")));

    // Undone: what the files had, written back.
    let undo = retag::plan_undo(&conn, plan.id).unwrap().unwrap();
    run(&undo).unwrap();
    let m = aoede::tags::read(&lab.music.join("A/01.mp3")).unwrap();
    assert_eq!((m.title.as_deref(), m.album.as_deref(), m.year, m.genre.as_deref(), m.album_artist), (Some("One"), Some("First"), Some(1998), Some("Pop"), None));

    // Without keeping originals: no copy in the trash.
    retag::set_keep_originals(&conn, false).unwrap();
    let plan = retag::plan(&conn, &[(ids[1], set(json!({ "track_no": 2, "compilation": true })))]).unwrap().unwrap();
    run(&plan).unwrap();
    let m = aoede::tags::read(&lab.music.join("A/02.flac")).unwrap();
    assert_eq!((m.track_no, m.compilation), (Some(2), true));
    assert!(!lab.music.join(format!(".aoede-trash/plan-{}", plan.id)).exists());

    // A file changed after the plan was made is not written.
    let plan = retag::plan(&conn, &[(ids[2], set(json!({ "title": "Drei" })))]).unwrap().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    lab.make("A/03.m4a", 660, &[("title", "Three, edited elsewhere")]);
    let err = run(&plan).unwrap_err();
    assert!(format!("{err:#}").contains("changed since"), "{err:#}");
    assert_eq!(aoede::tags::read(&lab.music.join("A/03.m4a")).unwrap().title.as_deref(), Some("Three, edited elsewhere"));
}

#[test]
fn editing_tags_copes_with_old_rips() {
    use aoede::{changes, retag};
    use lofty::prelude::*;
    use serde_json::json;
    let Some(lab) = Lab::new("retag-old") else { return };
    // An old rip, by hand: an ID3v2.3 tag with lyrics whose language is
    // zero bytes, 2000 zeros before the audio, the last frame cut short,
    // and an ID3v1 tag after it.
    lab.make("Old/raw.mp3", 440, &[]);
    let raw = std::fs::read(lab.music.join("Old/raw.mp3")).unwrap();
    std::fs::remove_file(lab.music.join("Old/raw.mp3")).unwrap();
    let skip = 10 + (usize::from(raw[6]) << 21 | usize::from(raw[7]) << 14 | usize::from(raw[8]) << 7 | usize::from(raw[9]));
    let audio = &raw[skip..raw.len() - 100];
    let frame = |id: &[u8], data: &[u8]| [id, &u32::try_from(data.len()).unwrap().to_be_bytes(), &[0, 0], data].concat();
    let frames = [frame(b"TIT2", b"\0Cut Short"), frame(b"TYER", b"\x001963"), frame(b"USLT", b"\0\0\0\0\0la la la")].concat();
    let n = frames.len();
    let seven = |shift: usize| u8::try_from(n >> shift & 0x7f).unwrap();
    let header = [b"ID3\x03\0\0".as_slice(), &[seven(21), seven(14), seven(7), seven(0)]].concat();
    let mut v1 = b"TAG".to_vec();
    for (text, width) in [("Cut Short", 30), ("Old Band", 30), ("Old Album", 30), ("1963", 4), ("", 30)] {
        let mut field = text.as_bytes().to_vec();
        field.resize(width, 0);
        v1.extend(field);
    }
    v1.push(255);
    let file = [header, frames.clone(), vec![0; 2000], audio.to_vec(), v1].concat();
    std::fs::write(lab.music.join("Old/01.mp3"), &file).unwrap();
    // Junk after the tag that starts like an AAC frame (FF F8): guessing
    // the type from the contents would take it for AAC.
    let header2 = [b"ID3\x03\0\0".as_slice(), &[seven(21), seven(14), seven(7), seven(0)]].concat();
    let fooled = [header2, frames.clone(), vec![0x10, 0x68, 0x3b, 0x8a, 0xff, 0xf8, 0x12, 0x13, 0, 0, 0, 0], audio.to_vec()].concat();
    std::fs::write(lab.music.join("Old/02.mp3"), &fooled).unwrap();
    // Damaged: a year of blank spaces (the tag reader gives up on it) and a
    // rating frame with no player named and no rating, only a play count
    // (the tag writer would make it a MusicBee 1-star rating).
    let popm = b"\0\0\0\0\0\x05".to_vec();
    let frames3 = [frame(b"TIT2", b"\0Damaged"), frame(b"TYER", b"\0    "), frame(b"POPM", &popm)].concat();
    let n3 = frames3.len();
    let size3 = |shift: usize| u8::try_from(n3 >> shift & 0x7f).unwrap();
    let damaged = [b"ID3\x03\0\0".as_slice(), &[size3(21), size3(14), size3(7), size3(0)], &frames3, audio].concat();
    std::fs::write(lab.music.join("Old/03.mp3"), &damaged).unwrap();
    // Only an ID3v1 tag, whose genre is a number from a fixed list.
    let mut only_v1 = b"TAG".to_vec();
    for (text, width) in [("Only Old", 30), ("Old Band", 30), ("Old Album", 30), ("1999", 4), ("", 30)] {
        let mut field = text.as_bytes().to_vec();
        field.resize(width, 0);
        only_v1.extend(field);
    }
    only_v1.push(67);
    std::fs::write(lab.music.join("Old/04.mp3"), [audio, &only_v1].concat()).unwrap();
    // A tag whose size runs on past its frames over bytes that are no
    // frame (filler, the start of the audio).
    let frames5 = [frame(b"TIT2", b"\0Runs On"), frame(b"TRCK", b"\x008")].concat();
    let junk = [vec![0x55; 300], vec![0xff, 0xfb, 0xb2, 0x04], vec![0x55; 100]].concat();
    let n5 = frames5.len() + junk.len();
    let size5 = |shift: usize| u8::try_from(n5 >> shift & 0x7f).unwrap();
    let runs_on = [b"ID3\x03\0\0".as_slice(), &[size5(21), size5(14), size5(7), size5(0)], &frames5, &junk, audio].concat();
    std::fs::write(lab.music.join("Old/05.mp3"), &runs_on).unwrap();
    let sound = retag::audio_digest(&lab.music.join("Old/01.mp3")).unwrap();
    assert!(sound.starts_with(&format!("{}:", audio.len())), "the audio found between the tags: {sound}");

    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Music", &lab.music, "music").unwrap();
    lab.scan(false);
    let id = lab.id_of("Old/01.mp3").unwrap();
    let set = json!({ "year": 1977, "title": "Cut Short (Mono)" }).as_object().unwrap().clone();
    let plan = retag::plan(&conn, &[(id, set)]).unwrap().unwrap();
    assert!(changes::claim(&conn, plan.id).unwrap());
    drop(conn);
    changes::apply(&lab.db(), &lab.dir, plan.id).unwrap();

    let conn = db::open(&lab.db()).unwrap();
    let fooled_id = lab.id_of("Old/02.mp3").unwrap();
    let fooled_sound = retag::audio_digest(&lab.music.join("Old/02.mp3")).unwrap();
    let second = retag::plan(&conn, &[(fooled_id, json!({ "genre": "Rock" }).as_object().unwrap().clone())]).unwrap().unwrap();
    assert!(changes::claim(&conn, second.id).unwrap());
    drop(conn);
    changes::apply(&lab.db(), &lab.dir, second.id).unwrap();
    assert_eq!(aoede::tags::read(&lab.music.join("Old/02.mp3")).unwrap().genre.as_deref(), Some("Rock"), "an MP3 that looks like AAC inside");
    assert_eq!(retag::audio_digest(&lab.music.join("Old/02.mp3")).unwrap(), fooled_sound);

    let conn = db::open(&lab.db()).unwrap();
    let damaged_id = lab.id_of("Old/03.mp3").unwrap();
    let damaged_sound = retag::audio_digest(&lab.music.join("Old/03.mp3")).unwrap();
    let third = retag::plan(&conn, &[(damaged_id, json!({ "genre": "Disco" }).as_object().unwrap().clone())]).unwrap().unwrap();
    assert!(third.warnings.iter().any(|w| w.contains("damaged tags")), "{:?}", third.warnings);
    assert!(changes::claim(&conn, third.id).unwrap());
    drop(conn);
    changes::apply(&lab.db(), &lab.dir, third.id).unwrap();
    let written = std::fs::read(lab.music.join("Old/03.mp3")).unwrap();
    assert_eq!(aoede::tags::read(&lab.music.join("Old/03.mp3")).unwrap().genre.as_deref(), Some("Disco"), "a damaged tag can be written");
    assert_eq!(retag::audio_digest(&lab.music.join("Old/03.mp3")).unwrap(), damaged_sound);
    let at = written.windows(4).position(|w| w == b"POPM").expect("the rating is still there");
    assert_eq!(&written[at + 10..at + 10 + popm.len()], popm.as_slice(), "the rating, as it was");

    let conn = db::open(&lab.db()).unwrap();
    let v1_id = lab.id_of("Old/04.mp3").unwrap();
    let fourth = retag::plan(&conn, &[(v1_id, json!({ "genre": "Psy-Trance" }).as_object().unwrap().clone())]).unwrap().unwrap();
    assert!(changes::claim(&conn, fourth.id).unwrap());
    drop(conn);
    changes::apply(&lab.db(), &lab.dir, fourth.id).unwrap();
    let m = aoede::tags::read(&lab.music.join("Old/04.mp3")).unwrap();
    assert_eq!(
        (m.genre.as_deref(), m.title.as_deref(), m.artist.as_deref(), m.album.as_deref(), m.year),
        (Some("Psy-Trance"), Some("Only Old"), Some("Old Band"), Some("Old Album"), Some(1999)),
        "a genre not in ID3v1's list goes into a new ID3v2 tag, with the rest"
    );
    assert!(std::fs::read(lab.music.join("Old/04.mp3")).unwrap().starts_with(b"ID3"));

    let conn = db::open(&lab.db()).unwrap();
    let runs_id = lab.id_of("Old/05.mp3").unwrap();
    let runs_sound = retag::audio_digest(&lab.music.join("Old/05.mp3")).unwrap();
    assert!(retag::id3_junk(&lab.music.join("Old/05.mp3")).is_some());
    let fifth = retag::plan(&conn, &[(runs_id, json!({ "genre": "Rock" }).as_object().unwrap().clone())]).unwrap().unwrap();
    assert!(fifth.warnings.iter().any(|w| w.contains("damaged tags")), "{:?}", fifth.warnings);
    assert!(changes::claim(&conn, fifth.id).unwrap());
    drop(conn);
    changes::apply(&lab.db(), &lab.dir, fifth.id).unwrap();
    let m = aoede::tags::read(&lab.music.join("Old/05.mp3")).unwrap();
    assert_eq!((m.genre.as_deref(), m.title.as_deref(), m.track_no), (Some("Rock"), Some("Runs On"), Some(8)), "a tag running on is written");
    assert_eq!(retag::audio_digest(&lab.music.join("Old/05.mp3")).unwrap(), runs_sound, "the same audio");
    assert!(retag::id3_junk(&lab.music.join("Old/05.mp3")).is_none());
    assert!(retag::id3_junk(&lab.music.join("Old/04.mp3")).is_none() && retag::id3_junk(&lab.music.join("Old/02.mp3")).is_none(), "sound tags are left alone");

    let path = lab.music.join("Old/01.mp3");
    let m = aoede::tags::read(&path).unwrap();
    assert_eq!((m.title.as_deref(), m.year), (Some("Cut Short (Mono)"), Some(1977)));
    assert_eq!(retag::audio_digest(&path).unwrap(), sound, "not one audio byte changed");
    let tagged = lofty::probe::Probe::open(&path).unwrap().read().unwrap();
    let lyrics = tagged.tag(lofty::tag::TagType::Id3v2).unwrap().get_items(lofty::tag::ItemKey::UnsyncLyrics).next().map(|i| (i.lang().to_owned(), i.value().text().map(str::to_owned)));
    assert_eq!(lyrics, Some((*b"XXX", Some("la la la".to_string()))), "the lyrics kept, their language now 'unknown'");
    assert_eq!(std::fs::read(lab.music.join(format!(".aoede-trash/plan-{}/Old/01.mp3", plan.id))).unwrap(), file, "the original kept as it was");
}

#[test]
fn an_album_is_looked_up_and_its_details_written() {
    const RIGHT: &str = "91a07ae5-2790-3af8-b91e-1b1b2d272bd1";
    const WRONG: &str = "22222222-2790-3af8-b91e-1b1b2d272bd1";
    use aoede::{changes, lookup, retag};
    use axum::extract::{Path as AxPath, RawQuery};
    use serde_json::{Value, json};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let Some(lab) = Lab::new("lookup") else { return };
    lab.make("1/01.mp3", 440, &[("title", "Love Me Do"), ("artist", "Beatles, The"), ("album", "1"), ("track", "1")]);
    lab.make("1/02.mp3", 550, &[("title", "From Me To You"), ("artist", "Beatles, The"), ("album", "1"), ("track", "2"), ("genre", "Rock")]);
    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Music", &lab.music, "music").unwrap();
    lab.scan(false);
    let ids = [lab.id_of("1/01.mp3").unwrap(), lab.id_of("1/02.mp3").unwrap()];

    // A stand-in for MusicBrainz: the release, and one with a track too many.
    let beatles = json!([{ "name": "The Beatles", "joinphrase": "", "artist": { "id": "b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d" } }]);
    let track = |n: i64, title: &str| json!({ "id": format!("aaaaaaaa-0000-0000-0000-00000000000{n}"), "position": n, "title": title, "length": 3000,
        "recording": { "id": format!("bbbbbbbb-0000-0000-0000-00000000000{n}") }, "artist-credit": beatles });
    let right = json!({ "id": RIGHT, "title": "1", "date": "2011-01-01", "country": "GB", "artist-credit": beatles,
        "genres": [], "release-group": { "first-release-date": "2000-11-13", "genres": [{ "name": "rock", "count": 2 }, { "name": "pop rock", "count": 5 }] }, "label-info": [{ "label": { "name": "Apple Records" } }],
        "media": [{ "position": 1, "format": "CD", "tracks": [track(1, "Love Me Do"), track(2, "From Me to You")] }] });
    let wrong = json!({ "id": WRONG, "title": "1+", "date": "2015", "artist-credit": beatles, "release-group": {},
        "media": [{ "position": 1, "format": "CD", "tracks": [track(1, "Love Me Do"), track(2, "From Me to You"), track(3, "She Loves You")] }] });
    let asked = Arc::new(AtomicUsize::new(0));
    let searched = Arc::new(std::sync::Mutex::new(String::new()));
    let titles_asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let app = {
        let (a1, a2, s1, t1) = (asked.clone(), asked.clone(), searched.clone(), titles_asked.clone());
        let (right, wrong) = (right.clone(), wrong.clone());
        axum::Router::new()
            .route("/release", axum::routing::get(move |RawQuery(q): RawQuery| async move {
                a1.fetch_add(1, Ordering::SeqCst);
                *s1.lock().unwrap() = q.unwrap_or_default();
                axum::Json(json!({ "releases": [
                    { "id": WRONG, "score": 100, "track-count": 3 },
                    { "id": RIGHT, "score": 90, "track-count": 2 } ] }))
            }))
            .route("/release/{id}", axum::routing::get(move |AxPath(id): AxPath<String>| async move {
                a2.fetch_add(1, Ordering::SeqCst);
                axum::Json(if id == RIGHT { right } else { wrong })
            }))
            // The artist's recordings by title: "From Me to You" is only on
            // the right release; a recording by another name is passed by.
            .route("/recording", axum::routing::get(move |RawQuery(q): RawQuery| async move {
                let q = q.unwrap_or_default();
                t1.lock().unwrap().push(q.clone());
                let on = |id: &str| json!({ "id": id, "track-count": if id == RIGHT { 2 } else { 3 } });
                axum::Json(if q.contains("From%20Me%20To%20You") {
                    json!({ "recordings": [ { "title": "From Me to You", "releases": [on(RIGHT)] },
                                            { "title": "Thank You Girl", "releases": [on(WRONG)] } ] })
                } else {
                    json!({ "recordings": [ { "title": "Love Me Do", "releases": [on(WRONG), on(RIGHT)] } ] })
                })
            }))
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    rt.spawn(async move { axum::serve(listener, app).await.unwrap() });

    let shared = parking_lot::Mutex::new(db::open(&lab.db()).unwrap());
    let src = lookup::Source { base: &base, db: &shared };
    let songs = lookup::songs(&conn, &ids).unwrap();
    let found = lookup::album(&src, &songs, "Beatles, The", "1", "").unwrap();
    assert_eq!(found.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), [RIGHT, WRONG], "the exact match first");
    assert!(found[0].exact && !found[1].exact);
    assert_eq!((found[0].year, found[0].original_year), (Some(2011), Some(2000)));
    let q = searched.lock().unwrap().clone();
    assert!(q.contains("artist%3A%22The%20Beatles%22"), "searched by the name as said: {q}");
    assert_eq!(asked.load(Ordering::SeqCst), 3, "one search, each release once");
    lookup::album(&src, &songs, "Beatles, The", "1", "").unwrap();
    assert_eq!(asked.load(Ordering::SeqCst), 3, "asked again: answered from the cache");

    // Only the artist: found by the songs' titles, the release holding
    // both first; no release search.
    let by_artist = lookup::album(&src, &songs, "Beatles, The", "", "").unwrap();
    assert_eq!(by_artist.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), [RIGHT, WRONG]);
    let titles = titles_asked.lock().unwrap().clone();
    assert_eq!(titles.len(), 2, "one search for each title: {titles:?}");
    assert!(titles.iter().all(|q| q.contains("artist%3A%22The%20Beatles%22")), "{titles:?}");
    assert_eq!(asked.load(Ordering::SeqCst), 3, "the releases from the cache, no release search");
    assert!(lookup::album(&src, &songs, " ", "", "").is_err(), "neither album nor artist: refused");

    // By a song's title alone: the releases it is on, the one with as many
    // tracks as there are songs first.
    titles_asked.lock().unwrap().clear();
    let by_title = lookup::album(&src, &songs, "", "", "From Me To You").unwrap();
    assert_eq!(by_title.first().map(|c| c.id.as_str()), Some(RIGHT));
    let asked_now = titles_asked.lock().unwrap().clone();
    assert_eq!(asked_now.len(), 1, "one search: {asked_now:?}");
    assert!(asked_now[0].contains("recording%3A%22From%20Me%20To%20You%22") && !asked_now[0].contains("artist"), "{asked_now:?}");

    assert_eq!(found[0].genres, ["Pop Rock", "Rock"], "the album's genres, most votes first");
    // Written as the page would (every field, the first year, the genre
    // only where there is none), checked as any edit.
    let edits: Vec<(i64, serde_json::Map<String, Value>)> = found[0].songs.iter().map(|s| {
        let mut set = s.set.clone();
        set.insert("year".into(), json!(found[0].original_year));
        if s.current["genre"].is_string() {
            set.remove("genre");
        }
        (s.track, set)
    }).collect();
    let plan = retag::plan(&conn, &edits).unwrap().unwrap();
    assert!(changes::claim(&conn, plan.id).unwrap());
    changes::apply(&lab.db(), &lab.dir, plan.id).unwrap();
    let m = aoede::tags::read(&lab.music.join("1/02.mp3")).unwrap();
    assert_eq!(
        (m.title.as_deref(), m.artist.as_deref(), m.album_artist.as_deref(), m.year, m.track_no, m.track_total, m.genre.as_deref()),
        (Some("From Me to You"), Some("The Beatles"), Some("The Beatles"), Some(2000), Some(2), Some(2), Some("Rock")),
        "MusicBrainz's details, and the genre it does not give kept"
    );
    assert_eq!((m.mb_album_id.as_deref(), m.mb_recording_id.as_deref()), (Some(RIGHT), Some("bbbbbbbb-0000-0000-0000-000000000002")));
    let first = aoede::tags::read(&lab.music.join("1/01.mp3")).unwrap();
    assert_eq!(first.genre.as_deref(), Some("Pop Rock"), "a song with no genre gets MusicBrainz's");
    assert_eq!(lab.field(ids[1], "mb_album_id"), RIGHT, "indexed with its MusicBrainz ids");
}

#[test]
fn one_folder_is_read_again_or_forgotten_and_read_again() {
    use aoede::{scan, stats};
    let Some(lab) = Lab::new("folder") else { return };
    lab.make("Rock/A/01.mp3", 440, &[("title", "One")]);
    lab.make("Rock/A/CD 2/01.mp3", 460, &[("title", "One, Disc Two")]);
    lab.make("Rock/AB/01.mp3", 480, &[("title", "Not inside Rock/A")]);
    lab.make("Pop/B/01.mp3", 550, &[("title", "Two")]);
    let conn = db::open(&lab.db()).unwrap();
    let lib = library::add(&conn, "Music", &lab.music, "music").unwrap();
    lab.scan(false);
    let (one, deep, ab, two) = (lab.id_of("Rock/A/01.mp3").unwrap(), lab.id_of("Rock/A/CD 2/01.mp3").unwrap(), lab.id_of("Rock/AB/01.mp3").unwrap(), lab.id_of("Pop/B/01.mp3").unwrap());
    stats::rate(&conn, 1, &[one], 5).unwrap();
    assert_eq!(scan::folder_counts(&conn, lib.id, "Rock/A").unwrap(), (2, 1, 0), "Rock/A and its CD 2; not Rock/AB");
    // The index out of step with the files, as after an edit elsewhere
    // that kept the size and time.
    for id in [one, deep, ab, two] {
        conn.execute("UPDATE tracks SET title = 'stale' WHERE id = ?1", [id]).unwrap();
    }
    let scanner = Scanner::default();
    scanner.run_folder(&lab.db(), &lab.dir, lib.id, "Rock/A", false).unwrap();
    assert_eq!((lab.field(one, "title"), lab.field(deep, "title")), ("One".into(), "One, Disc Two".into()), "every file in the folder read again");
    assert_eq!((lab.field(ab, "title"), lab.field(two, "title")), ("stale".into(), "stale".into()), "nothing outside it");
    assert_eq!(lab.id_of("Rock/A/01.mp3"), Some(one), "the same song");
    let rating: i64 = conn.query_row("SELECT rating FROM user_tracks WHERE track_id = ?1", [one], |r| r.get(0)).unwrap();
    assert_eq!(rating, 5, "with its rating");
    assert_eq!(scanner.progress.lock().scope, "Rock/A");

    // Forgotten, then read again: new songs, the rating gone, the files there.
    scanner.run_folder(&lab.db(), &lab.dir, lib.id, "Rock/A", true).unwrap();
    assert_eq!(scanner.progress.lock().forgotten, 2);
    let again = lab.id_of("Rock/A/01.mp3").unwrap();
    assert_ne!(again, one, "a new song");
    let rated: i64 = conn.query_row("SELECT count(*) FROM user_tracks WHERE track_id = ?1 AND rating > 0", [again], |r| r.get(0)).unwrap();
    assert_eq!(rated, 0);
    assert!(lab.music.join("Rock/A/01.mp3").exists() && lab.music.join("Rock/A/CD 2/01.mp3").exists(), "the files are not touched");
    assert_eq!(lab.id_of("Pop/B/01.mp3"), Some(two));
    assert_eq!(lab.id_of("Rock/AB/01.mp3"), Some(ab));

    // A folder that is not there: refused, nothing forgotten.
    assert!(scanner.run_folder(&lab.db(), &lab.dir, lib.id, "Rock/Nope", true).is_err());
    assert_eq!(scan::folder_counts(&conn, lib.id, "").unwrap().0, 4);
}

#[test]
fn a_lookup_starts_from_the_album_or_the_folder() {
    use aoede::lookup;
    let Some(lab) = Lab::new("lookup-start") else { return };
    lab.make("Soundtracks/Tenchi Collection/Tenchi CD 1/(01) cd1 Tenchi.mp3", 440, &[]);
    lab.make("Soundtracks/Tenchi Collection/Tenchi CD 1/(02) cd1 Ai no.mp3", 450, &[]);
    lab.make("Soundtracks/Tenchi Collection/Tenchi CD 2/(01) cd2 Ending.mp3", 460, &[]);
    lab.make("Rock/Queen/Jazz/01.mp3", 470, &[("title", "Mustapha"), ("artist", "Queen"), ("album", "Jazz")]);
    lab.make("Rock/Queen/Untagged Live/01 - Intro.mp3", 480, &[]);
    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Music", &lab.music, "music").unwrap();
    lab.scan(false);
    let tenchi = lab.id_of("Soundtracks/Tenchi Collection/Tenchi CD 1/(01) cd1 Tenchi.mp3").unwrap();
    let s = lookup::start(&conn, tenchi).unwrap();
    assert_eq!((s.by, s.album.as_str(), s.artist.as_str(), s.tracks.len()), ("folder", "Tenchi Collection", "", 3), "both discs; a genre is no artist");
    let songs = lookup::songs(&conn, &s.tracks).unwrap();
    assert_eq!((songs[0].title.as_str(), songs[0].track_no, songs[0].disc_no), ("Tenchi", Some(1), Some(1)));
    assert_eq!((songs[2].title.as_str(), songs[2].track_no, songs[2].disc_no), ("Ending", Some(1), Some(2)));
    let s = lookup::start(&conn, lab.id_of("Rock/Queen/Jazz/01.mp3").unwrap()).unwrap();
    assert_eq!((s.by, s.album.as_str(), s.artist.as_str()), ("album", "Jazz", "Queen"));
    let s = lookup::start(&conn, lab.id_of("Rock/Queen/Untagged Live/01 - Intro.mp3").unwrap()).unwrap();
    assert_eq!((s.album.as_str(), s.artist.as_str()), ("Untagged Live", "Queen"), "Genre/Artist/Album folders");
}

#[test]
fn a_damaged_m4a_is_repaired_on_a_copy_and_put_back_by_undo() {
    use aoede::{changes, mp4fix, retag};
    use serde_json::json;
    let Some(lab) = Lab::new("mp4fix") else { return };
    std::fs::create_dir_all(lab.music.join("Lounge")).unwrap();
    let long = "x".repeat(6000);
    for name in ["01", "02"] {
        let ok = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=4", "-c:a", "aac", "-b:a", "64k", "-movflags", "+faststart"])
            .args(["-metadata", "title=Fever", "-metadata", &format!("comment={long}")])
            .arg(lab.music.join(format!("Lounge/{name}.m4a")))
            .status()
            .unwrap()
            .success();
        assert!(ok);
    }
    // What a careless tag editor did: shrank the comment and moved the
    // audio up, leaving the moov box's size and the chunk offsets as they were.
    let good = std::fs::read(lab.music.join("Lounge/01.m4a")).unwrap();
    let at = good.windows(1000).position(|w| w.iter().all(|&b| b == b'x')).unwrap();
    let shrink = |bytes: &[u8], end: usize| {
        let mut b = [&bytes[..at], &bytes[at + 4000..end]].concat();
        // The tag list itself made right (the comment, its data, the list),
        // the boxes around it (meta, udta, moov) left as they were.
        for name in [b"data", b"\xa9cmt", b"ilst"] {
            let i = b[..at].windows(4).rposition(|w| w == name).unwrap() - 4;
            let n = u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) - 4000;
            b[i..i + 4].copy_from_slice(&n.to_be_bytes());
        }
        b
    };
    let broken = shrink(&good, good.len());
    std::fs::write(lab.music.join("Lounge/01.m4a"), &broken).unwrap();
    // And one past saving: its audio box is cut short too.
    let other = std::fs::read(lab.music.join("Lounge/02.m4a")).unwrap();
    let cut = shrink(&other, other.len() - 500);
    std::fs::write(lab.music.join("Lounge/02.m4a"), &cut).unwrap();
    library::add(&db::open(&lab.db()).unwrap(), "Test", &lab.music, "music").unwrap();
    lab.scan(true);
    assert!(!mp4fix::sound(&lab.music.join("Lounge/01.m4a")).unwrap());
    let conn = db::open(&lab.db()).unwrap();
    let (one, two) = (lab.id_of("Lounge/01.m4a").unwrap(), lab.id_of("Lounge/02.m4a").unwrap());
    let found: Vec<i64> = mp4fix::damaged(&conn, None, &[]).unwrap().iter().map(|d| d.id).collect();
    assert_eq!(found, [one, two]);

    // Editing its details is refused, saying why.
    let refused = retag::plan(&conn, &[(one, json!({ "genre": "Lounge" }).as_object().unwrap().clone())]).unwrap().unwrap_err();
    assert!(refused[0].problem.contains("damaged"), "{:?}", refused[0].problem);
    // The one without its whole audio cannot be repaired: alone, refused;
    // with others, left out and said so.
    let refused = mp4fix::plan(&conn, &[two]).unwrap().unwrap_err();
    assert_eq!((refused.len(), refused[0].name.as_str()), (1, "Lounge/02.m4a"));
    let plan = mp4fix::plan(&conn, &[one, two]).unwrap().unwrap();
    assert_eq!(plan.steps.len(), 1);
    assert!(plan.warnings[0].starts_with("Lounge/02.m4a: It cannot be repaired"), "{:?}", plan.warnings);
    assert!(changes::claim(&conn, plan.id).unwrap());
    drop(conn);
    changes::apply(&lab.db(), &lab.dir, plan.id).unwrap();
    let path = lab.music.join("Lounge/01.m4a");
    assert!(mp4fix::sound(&path).unwrap());
    mp4fix::verify(&path).expect("the whole song plays");
    assert_eq!(aoede::tags::read(&path).unwrap().title.as_deref(), Some("Fever"), "its tags kept");
    let kept = lab.music.join(format!(".aoede-trash/plan-{}/Lounge/01.m4a", plan.id));
    assert_eq!(std::fs::read(&kept).unwrap(), broken, "the original kept as it was");

    // Now its details can be edited.
    let conn = db::open(&lab.db()).unwrap();
    assert!(retag::plan(&conn, &[(one, json!({ "genre": "Lounge" }).as_object().unwrap().clone())]).unwrap().is_ok());

    // Undo puts the original back.
    let shared = parking_lot::Mutex::new(conn);
    let undo = retag::plan_undo_shared(&shared, plan.id).unwrap().unwrap();
    assert_eq!(undo.steps[0].op, "unrepair");
    assert!(changes::claim(&shared.lock(), undo.id).unwrap());
    drop(shared);
    changes::apply(&lab.db(), &lab.dir, undo.id).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), broken);
    assert!(!kept.exists());
}

#[test]
fn one_copy_of_each_song_keeps_albums_whole() {
    use aoede::browse::{self, Filter};
    let Some(lab) = Lab::new("dups") else { return };
    let song = [("artist", "Band"), ("title", "Hit")];
    lab.make("Band/Album/01 Hit.mp3", 440, &[song[0], song[1], ("album", "Album")]);
    lab.make("Band/Album/02 Other.mp3", 450, &[("artist", "Band"), ("title", "Other"), ("album", "Album")]);
    lab.make("Various/Now 1/05 Hit.mp3", 460, &[song[0], song[1], ("album", "Now 1"), ("album_artist", "Various Artists")]);
    lab.make("Lossless/Album/01 Hit.flac", 470, &[song[0], song[1], ("album", "Album")]);
    let conn = db::open(&lab.db()).unwrap();
    library::add(&conn, "Test", &lab.music, "music").unwrap();
    lab.scan(false);
    let id = |p: &str| lab.id_of(p).unwrap();
    let rank = |p: &str| conn.query_row("SELECT dup_rank FROM tracks WHERE id = ?1", [id(p)], |r| r.get::<_, Option<i64>>(0)).unwrap();
    assert_eq!(
        [rank("Lossless/Album/01 Hit.flac"), rank("Band/Album/01 Hit.mp3"), rank("Various/Now 1/05 Hit.mp3"), rank("Band/Album/02 Other.mp3")],
        [Some(0), Some(1), Some(2), None],
        "lossless first, then the album's own copy over the compilation's; a song with no copy has no rank"
    );
    // The Better copy column: the lossless copy for both MP3s, none for it
    // or for the two MP3s against each other (the same bit rate).
    let better = |p: &str| {
        let rows = browse::by_ids(&conn, 1, &[id(p)]).unwrap();
        rows[0].better.as_ref().map(|b| (b.id, b.format.clone()))
    };
    let flac = id("Lossless/Album/01 Hit.flac");
    assert_eq!(better("Band/Album/01 Hit.mp3"), Some((flac, "flac".to_string())));
    assert_eq!(better("Various/Now 1/05 Hit.mp3"), Some((flac, "flac".to_string())));
    assert_eq!((better("Lossless/Album/01 Hit.flac"), better("Band/Album/02 Other.mp3")), (None, None));
    let paths = |f: &Filter| browse::tracks(&conn, f, "title", false, 0, 50).unwrap().rows.iter().map(|r| r.path.clone()).collect::<Vec<_>>();
    let one = Filter { one_copy: true, ..yours() };
    assert_eq!(paths(&yours()).len(), 4, "off: every copy");
    assert_eq!(paths(&one), ["Lossless/Album/01 Hit.flac", "Band/Album/02 Other.mp3"]);
    assert_eq!(paths(&Filter { q: Some("hit".into()), ..one.clone() }), ["Lossless/Album/01 Hit.flac"], "search too");
    // An album keeps every track: the compilation stays whole.
    assert_eq!(paths(&Filter { album: Some("Now 1".into()), ..one.clone() }), ["Various/Now 1/05 Hit.mp3"]);
    // Within a filter the best copy it shows is kept: the compilation's
    // artist shows its copy when the better ones are under another.
    assert_eq!(paths(&Filter { artist: Some("Various Artists".into()), ..one.clone() }), ["Various/Now 1/05 Hit.mp3"]);
    // The browser and albums are left whole.
    assert_eq!(browse::columns(&conn, &one).unwrap().albums.len(), browse::columns(&conn, &yours()).unwrap().albums.len());

    // A copy chosen by hand shows instead, and stays chosen after a scan.
    assert!(aoede::dups::choose(&conn, id("Various/Now 1/05 Hit.mp3")).unwrap());
    lab.scan(true);
    assert_eq!(paths(&one), ["Various/Now 1/05 Hit.mp3", "Band/Album/02 Other.mp3"]);
    assert!(!aoede::dups::choose(&conn, id("Band/Album/02 Other.mp3")).unwrap(), "no other copy");

    // Each person's own setting.
    aoede::dups::set_one_copy(&conn, 1, true).unwrap();
    assert!(aoede::dups::one_copy(&conn, 1).unwrap() && !aoede::dups::one_copy(&conn, 2).unwrap());
}
