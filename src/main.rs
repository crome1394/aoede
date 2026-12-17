//! Command line: run the server.

use std::io::IsTerminal;
use std::path::Path;

use anyhow::{Context, Result, bail};
use aoede::config::Config;
use aoede::{App, auth, backup, db, export, library, playlists, scan, users};

const HELP: &str = "\
Aoede: a music library and player for the browser

Usage:
  aoede                                  run the server
  aoede library add <name> <folder> [--kind music|mixes|audiobooks]
                                         add a music folder (kind: music)
  aoede library list                     list libraries and what is in them
  aoede library skip <name> <folder>     leave a folder out of scans
  aoede library waveforms <name> on|off  scans work out seek-bar waveforms too
  aoede library unskip <name> <folder>   take it back in
  aoede library move <name> <folder>     point a library at another folder;
                                         the next scan finds its songs there
  aoede library rename <name> <new>      rename a library
  aoede library remove <name>            take a library out of Aoede, with its
                                         songs' plays and playlist places
                                         (the files are not touched)
  aoede playlist list                    list playlists and their song counts
  aoede playlist import <file.m3u> [<name>]
                                         make a playlist from an .m3u file,
                                         finding its songs in the libraries
  aoede network port <port>|reset        port to listen on after a restart
                                         (reset: the one in the settings file)
  aoede password [<name>]                set someone's password (the first
                                         admin's when no name is given);
                                         signs their devices out
  aoede user list                        list the people and what they may do
  aoede user add <name> [--admin]        add someone (asks for a password)
  aoede setup-code                       a one-time code to set the first
                                         admin's password in the browser,
                                         for a day
  aoede scan [<name>] [--full]           scan one library or all of them;
                                         --full checks every file, not only
                                         folders that changed
  aoede backup                           back the database up now
  aoede backup list                      list the backups
  aoede restore <backup>                 put a backup (a name from the list,
                                         or a file) in place of the database;
                                         stop Aoede first
  aoede export <file.json>               ratings, plays and playlists as JSON
  aoede import <file.json>               add them back (finds songs by path,
                                         then by tags; never lowers anything)
  aoede --version

Scans and the rest only read the music folders.

Playlists, export and import are each person's own: these commands act for
the first admin, or for AOEDE_USER=<name>.

Settings come from AOEDE_* environment variables; see aoede.env.example.";

/// Reads `AOEDE_*=value` lines from the settings file the service uses
/// (`/etc/aoede.env`, or `AOEDE_ENV_FILE`), so commands typed in a shell see
/// the same settings as the server. Variables already set win.
fn load_env_file() {
    let path = std::env::var("AOEDE_ENV_FILE").unwrap_or_else(|_| "/etc/aoede.env".into());
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    for line in text.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim();
        if line.starts_with('#') || !(key.starts_with("AOEDE_") || key == "RUST_LOG") || std::env::var_os(key).is_some() {
            continue;
        }
        let value = value.trim().trim_matches('"');
        // Safe: nothing else is running yet; this is the first thing main does.
        unsafe { std::env::set_var(key, value) };
    }
}

/// A command run as root would leave root-owned files in the service's data
/// folder, and the service could then no longer write there.
fn refuse_wrong_owner(cfg: &Config) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let (Ok(data), Ok(me)) = (std::fs::metadata(&cfg.data), std::fs::metadata("/proc/self")) else { return Ok(()) };
    if data.uid() != me.uid() {
        bail!(
            "{} belongs to another user. Run this as that user, for example:\n  runuser -u aoede -- aoede {}",
            cfg.data.display(),
            std::env::args().skip(1).collect::<Vec<_>>().join(" ")
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    load_env_file();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] | ["serve"] => serve(),
        ["--version" | "-V" | "version"] => {
            println!("aoede {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["--help" | "-h" | "help"] => {
            println!("{HELP}");
            Ok(())
        }
        ["library", "add", name, folder] => library_add(name, folder, "music"),
        ["library", "add", name, folder, "--kind", kind] => library_add(name, folder, kind),
        ["library", "list"] => library_list(),
        ["library", "skip", name, folder] => library_skip(name, folder, true),
        ["library", "unskip", name, folder] => library_skip(name, folder, false),
        ["library", "waveforms", name, on @ ("on" | "off")] => library_waveforms(name, *on == "on"),
        ["library", "move", name, folder] => library_change(name, |c, id| library::set_path(c, id, Path::new(folder))),
        ["library", "rename", name, new] => library_change(name, |c, id| library::rename(c, id, new)),
        ["library", "remove", name] => library_remove(name),
        ["playlist", "list"] => playlist_list(),
        ["playlist", "import", file] => playlist_import(file, None),
        ["playlist", "import", file, name] => playlist_import(file, Some(name)),
        ["password"] => password(None),
        ["password", name] => password(Some(name)),
        ["user", "list"] => user_list(),
        ["user", "add", name] => user_add(name, false),
        ["user", "add", name, "--admin"] => user_add(name, true),
        ["setup-code"] => setup_code(),
        ["network", "port", "reset"] => network_port(None),
        ["network", "port", port] => network_port(Some(port)),
        ["backup"] => backup_cmd("manual"),
        ["backup", "--before-upgrade"] => backup_cmd("before-upgrade"),
        ["backup", "list"] => backup_list(),
        ["restore", from] => restore_cmd(from),
        ["export", file] => export_cmd(file),
        ["import", file] => import_cmd(file),
        ["scan"] => scan_cmd(None, false),
        ["scan", "--full"] => scan_cmd(None, true),
        ["scan", name] => scan_cmd(Some(name), false),
        ["scan", name, "--full"] | ["scan", "--full", name] => scan_cmd(Some(name), true),
        _ => {
            eprintln!("{HELP}");
            std::process::exit(2);
        }
    }
}

fn open_db(cfg: &Config) -> Result<rusqlite::Connection> {
    refuse_wrong_owner(cfg)?;
    make_private_dir(&cfg.data)?;
    db::open(&cfg.db_path())
}

fn make_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if !dir.exists() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn find_library(conn: &rusqlite::Connection, name: &str) -> Result<library::Library> {
    library::by_name(conn, name)?.with_context(|| format!("no library called {name:?} (see: aoede library list)"))
}

fn library_add(name: &str, folder: &str, kind: &str) -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    let lib = library::add(&conn, name, Path::new(folder), kind)?;
    println!("Added {:?} ({}, {}). Scan it with: aoede scan {:?}", lib.name, lib.kind, lib.path.display(), lib.name);
    Ok(())
}

fn library_list() -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    let list = library::summaries(&conn)?;
    if list.is_empty() {
        println!("No libraries yet. Add one with: aoede library add <name> <folder>");
    }
    for s in list {
        let l = &s.library;
        println!("{}  ({}, {})", l.name, l.kind, l.path.display());
        println!(
            "  {} tracks, {} h, {:.1} GB; {} missing, {} unreadable",
            s.tracks,
            s.seconds / 3600,
            s.bytes as f64 / 1e9,
            s.missing,
            s.unreadable
        );
        if !l.skip.is_empty() {
            println!("  skipped: {}", l.skip.join(", "));
        }
    }
    Ok(())
}

fn library_change(name: &str, change: impl FnOnce(&rusqlite::Connection, i64) -> Result<library::Library>) -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    let lib = change(&conn, find_library(&conn, name)?.id)?;
    println!("{}  ({}, {}). Scan it with: aoede scan {:?}", lib.name, lib.kind, lib.path.display(), lib.name);
    Ok(())
}

fn library_remove(name: &str) -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    let lib = find_library(&conn, name)?;
    library::remove(&conn, lib.id)?;
    println!("Removed {:?}; its files in {} were not touched.", lib.name, lib.path.display());
    Ok(())
}

fn library_skip(name: &str, folder: &str, skip: bool) -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    let lib = find_library(&conn, name)?;
    let lib = library::set_skip(&conn, lib.id, folder, skip)?;
    println!("{}: skipped folders: {}", lib.name, if lib.skip.is_empty() { "none".into() } else { lib.skip.join(", ") });
    Ok(())
}

/// Sets the port in the database (as Settings → Network does), or takes it
/// out so the settings file's port is used again: the way back if a change
/// from the page ever locks you out. Takes effect when Aoede restarts.
/// Whom the playlist, export and import commands act for: the person
/// `AOEDE_USER` names, or else the first admin.
fn cli_user(conn: &rusqlite::Connection) -> Result<users::User> {
    match std::env::var("AOEDE_USER").ok().filter(|n| !n.trim().is_empty()) {
        Some(n) => users::by_name(conn, &n)?.with_context(|| format!("AOEDE_USER: there is no one called {n:?} (see aoede user list)")),
        None => users::first_admin(conn)?.context("there is no admin"),
    }
}

fn playlist_list() -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    for p in playlists::list(&conn, cli_user(&conn)?.id)? {
        let kind = match p.kind {
            playlists::Kind::List => "",
            playlists::Kind::Smart => " (smart)",
            playlists::Kind::Folder => " (folder)",
        };
        println!("{}{kind}: {} songs, {:.1} hours", p.name, p.count, p.seconds as f64 / 3600.0);
    }
    Ok(())
}

fn playlist_import(file: &str, name: Option<&str>) -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    let bytes = std::fs::read(file).with_context(|| format!("reading {file}"))?;
    // .m3u files from Windows players are often not UTF-8.
    let text = String::from_utf8(bytes.clone()).unwrap_or_else(|_| bytes.iter().map(|&b| char::from(b)).collect());
    let stem = Path::new(file).file_stem().map_or_else(|| "Imported".into(), |s| s.to_string_lossy().into_owned());
    let done = playlists::import_m3u(&conn, cli_user(&conn)?.id, name.unwrap_or(&stem), &text, None)?;
    println!("Made playlist {:?} with {} songs.", name.unwrap_or(&stem), done.added);
    if !done.missing.is_empty() {
        println!("Not found ({}):", done.missing.len());
        for m in &done.missing {
            println!("  {m}");
        }
    }
    Ok(())
}

/// Copies the database as it is: it is not upgraded first (the install
/// script backs up with the new binary before the upgrade).
fn backup_cmd(kind: &str) -> Result<()> {
    let cfg = Config::from_env()?;
    let path = cfg.db_path();
    if !path.exists() {
        bail!("there is no database at {} yet", path.display());
    }
    let conn = rusqlite::Connection::open(&path)?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    let b = backup::make(&conn, &cfg.data, kind)?;
    println!("Backed up to {} ({} MB).", backup::dir(&cfg.data).join(&b.name).display(), b.size.div_ceil(1_000_000));
    Ok(())
}

fn backup_list() -> Result<()> {
    let cfg = Config::from_env()?;
    let all = backup::list(&cfg.data)?;
    if all.is_empty() {
        println!("No backups yet in {}.", backup::dir(&cfg.data).display());
    }
    for b in all {
        println!("{:<48} {:<15} {:>8} MB", b.name, b.kind, b.size.div_ceil(1_000_000));
    }
    Ok(())
}

fn restore_cmd(from: &str) -> Result<()> {
    let cfg = Config::from_env()?;
    // Refuses while the server runs: it holds this lock.
    let _lock = db::lock_data_dir(&cfg.data)?;
    let path = match backup::find(&cfg.data, from)? {
        Some(p) => p,
        None if Path::new(from).is_file() => Path::new(from).to_path_buf(),
        None => bail!("{from} is neither a backup (see aoede backup list) nor a file"),
    };
    let schema = backup::restore(&cfg.data, &cfg.db_path(), &path)?;
    println!("Restored {} (schema {schema}). The database it replaced is kept as a before-restore backup.", path.display());
    println!("Start Aoede again: systemctl start aoede");
    Ok(())
}

fn export_cmd(file: &str) -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    let who = cli_user(&conn)?;
    let ex = export::export(&conn, who.id)?;
    std::fs::write(file, serde_json::to_vec_pretty(&ex)?).with_context(|| format!("writing {file}"))?;
    println!("Wrote {}'s ratings and plays of {} songs and {} playlists to {file}.", who.name, ex.songs.len(), ex.playlists.len());
    Ok(())
}

fn import_cmd(file: &str) -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    let ex: export::Export = serde_json::from_slice(&std::fs::read(file).with_context(|| format!("reading {file}"))?)
        .with_context(|| format!("{file} is not an Aoede export"))?;
    let who = cli_user(&conn)?;
    println!("Importing for {}.", who.name);
    let done = export::import(&conn, who.id, &ex)?;
    println!("Songs: {} found, {} changed, {} not in the library.", done.songs_matched, done.songs_changed, done.songs_missing);
    println!("Playlists: {} made, {} already here.", done.playlists_made, done.playlists_kept.len());
    for m in &done.missing {
        println!("  not found: {m}");
    }
    Ok(())
}

/// Asks twice on a terminal; reads one line when piped (for scripts).
/// A new password, asked twice on a terminal; one line when piped.
fn read_password() -> Result<String> {
    Ok(if std::io::stdin().is_terminal() {
        let first = rpassword::prompt_password("New password: ")?;
        let second = rpassword::prompt_password("Again: ")?;
        if first != second {
            bail!("the two entries differ");
        }
        first
    } else {
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::stdin().lock(), &mut line)?;
        line.trim_end_matches(['\r', '\n']).to_string()
    })
}

/// Sets someone's password: the first admin's when no name is given.
fn password(name: Option<&str>) -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    let user = match name {
        Some(n) => users::by_name(&conn, n)?.with_context(|| format!("there is no one called {n:?} (see aoede user list)"))?,
        None => users::first_admin(&conn)?.context("there is no admin")?,
    };
    if name.is_none() {
        println!("Setting the password of {} (an admin).", user.name);
    }
    auth::set_password(&conn, user.id, &read_password()?)?;
    db::log_as(&conn, user.id, "password-set", "on the server", "", "aoede password");
    println!("Password set. {}'s devices were signed out.", user.name);
    Ok(())
}

fn user_list() -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    for u in users::list(&conn)? {
        let mut may = Vec::new();
        if u.admin {
            may.push("admin");
        } else {
            if u.add_music {
                may.push("add music");
            }
            if u.fix_library {
                may.push("fix the library");
            }
        }
        let password = if u.has_password { "" } else { "  (no password yet)" };
        println!("{:<24} {}{password}", u.name, if may.is_empty() { "listens".into() } else { may.join(", ") });
    }
    Ok(())
}

fn user_add(name: &str, admin: bool) -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    let password = read_password()?;
    if password.chars().count() < auth::MIN_PASSWORD {
        bail!("use at least {} characters", auth::MIN_PASSWORD);
    }
    let hash = auth::hash_password(&password)?;
    let u = users::create(&conn, name, Some(&hash), admin, admin, admin)?;
    db::log(&conn, "user-added", &u.name, "", "aoede user add");
    println!("Added {}{}. Change what they may do on the Users page.", u.name, if admin { " (an admin)" } else { "" });
    Ok(())
}

fn setup_code() -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    let code = auth::new_setup_code(&conn)?;
    db::log(&conn, "setup-code-made", "", "", "aoede setup-code");
    println!("Setup code: {code}");
    println!(
        "Open Aoede: with no password yet it asks for this code; otherwise choose \"Forgot the password?\". It works once, for {} hours.",
        auth::SETUP_CODE_LIFE / 3600
    );
    Ok(())
}

fn network_port(port: Option<&str>) -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    match port {
        None => {
            conn.execute("DELETE FROM settings WHERE key = 'net.port'", [])?;
            println!("Aoede will listen on port {} (from the settings file) after: systemctl restart aoede", cfg.addr.port());
        }
        Some(p) => {
            let port: u16 = p.parse().ok().filter(|p| *p >= 1024).context("a port is a number from 1024 to 65535")?;
            db::set_setting(&conn, "net.port", &port.to_string())?;
            println!("Aoede will listen on port {port} after: systemctl restart aoede");
        }
    }
    Ok(())
}

fn library_waveforms(name: &str, on: bool) -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    let lib = find_library(&conn, name)?;
    library::set_waveforms(&conn, lib.id, on)?;
    println!("{}: scans {} waveforms ahead of time", lib.name, if on { "work out" } else { "do not work out" });
    Ok(())
}

fn scan_cmd(name: Option<&str>, full: bool) -> Result<()> {
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    let ids = match name {
        Some(n) => vec![find_library(&conn, n)?.id],
        None => Vec::new(),
    };
    drop(conn);
    let scanner = std::sync::Arc::new(scan::Scanner::default());
    let worker = {
        let (scanner, db_path, data) = (scanner.clone(), cfg.db_path(), cfg.data.clone());
        std::thread::spawn(move || scanner.run(&db_path, &data, &ids, full))
    };
    let line = |p: &scan::Progress| {
        let waves = if p.waves_total > 0 {
            format!("; waveforms {} of {}{}", p.waves_done, p.waves_total, if p.waves_failed > 0 { format!(" ({} failed)", p.waves_failed) } else { String::new() })
        } else {
            String::new()
        };
        let chapters = if p.chapters_checked > 0 {
            format!("; chapters looked for in {} songs, found in {}", p.chapters_checked, p.with_chapters)
        } else {
            String::new()
        };
        format!(
            "{}: {} folders ({} looked at), {} files ({} read): {} new, {} changed, {} moved, {} missing, {} unreadable, {} errors{chapters}{waves}",
            p.library, p.folders, p.folders_read, p.files, p.files_read, p.added, p.updated, p.moved, p.missing, p.unreadable, p.errors
        )
    };
    let started = std::time::Instant::now();
    let mut shown = started;
    while !worker.is_finished() {
        std::thread::sleep(std::time::Duration::from_millis(200));
        if shown.elapsed().as_secs() >= 5 {
            eprintln!("{}", line(&scanner.progress.lock()));
            shown = std::time::Instant::now();
        }
    }
    let result = worker.join().map_err(|_| anyhow::anyhow!("the scan stopped unexpectedly"))?;
    println!("{}", line(&scanner.progress.lock()));
    println!("Took {:.1} s", started.elapsed().as_secs_f64());
    result
}

#[tokio::main]
async fn serve() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_target(false)
        // Colour codes only on a terminal; the journal gets plain text.
        .with_ansi(std::io::stdout().is_terminal())
        .init();
    let cfg = Config::from_env()?;
    let conn = open_db(&cfg)?;
    // Kept until the process ends.
    let _running = db::lock_data_dir(&cfg.data)?;
    if !cfg.addr.ip().is_loopback() && cfg.allow_from.is_empty() {
        tracing::warn!("listening on {} with AOEDE_ALLOW_FROM unset: anything that can reach this port can connect", cfg.addr);
    }
    // A port changed from the page (Settings → Network) wins over the file's.
    let mut addr = cfg.addr;
    if let Some(port) = db::setting(&conn, "net.port")?.and_then(|p| p.parse::<u16>().ok()) {
        addr.set_port(port);
    }
    let state = App::new(cfg, conn);
    daily_backups(&state);
    state.net.set_router(aoede::router(state.clone()));
    state.net.open(addr).await?;
    tracing::info!("Aoede {} started", env!("CARGO_PKG_VERSION"));
    shutdown().await;
    state.net.shut_down().await;
    tracing::info!("stopped");
    Ok(())
}

/// Backs the database up once a day while running (see `backup`).
fn daily_backups(state: &aoede::State) {
    let (db_path, data) = (state.cfg.db_path(), state.cfg.data.clone());
    tokio::spawn(async move {
        // Not in the first minutes: an upgrade has just made one.
        tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        loop {
            let (db_path, data) = (db_path.clone(), data.clone());
            let made = tokio::task::spawn_blocking(move || -> Result<()> {
                if backup::daily_due(&data)? {
                    backup::make(&db::open(&db_path)?, &data, "daily")?;
                }
                Ok(())
            })
            .await;
            if let Ok(Err(e)) = made {
                tracing::error!("daily backup: {e:#}");
            }
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });
}

async fn shutdown() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("signal handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}
