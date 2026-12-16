//! Command line: run the server.

use std::io::IsTerminal;
use std::path::Path;

use anyhow::{Context, Result, bail};
use aoede::config::Config;
use aoede::{App, db};

const HELP: &str = "\
Aoede: a music library and player for the browser

Usage:
  aoede             run the server
  aoede --version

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
    let addr = cfg.addr;
    let state = App::new(cfg, conn);
    let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("listening on {addr}"))?;
    tracing::info!("Aoede {} listening on http://{addr}", env!("CARGO_PKG_VERSION"));
    aoede::serve::run(listener, aoede::router(state), aoede::serve::Limits::default(), shutdown()).await;
    tracing::info!("stopped");
    Ok(())
}

async fn shutdown() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("signal handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}
