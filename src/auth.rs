//! Signing in. Aoede has one user, so one password and no user name.
//!
//! The same building blocks as Davit: Argon2id for the password, 256-bit
//! random session tokens of which the database keeps only a SHA-256 hash,
//! and a wrong-guess limit per address.
//!
//! The first password (or a new one, if it is forgotten) is set in the
//! browser with a one-time setup code that only someone on the server can
//! make (`aoede setup-code`), or straight from a terminal there
//! (`aoede password`).

use std::collections::HashMap;
use std::fmt::Write as _;

use anyhow::Result;
use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use base64::Engine as _;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::db;

pub const SESSION_COOKIE: &str = "aoede_session";
/// The smallest password accepted.
pub const MIN_PASSWORD: usize = 10;
/// "Keep me signed in": a session lasts this long after its last use.
pub const LONG_SESSION: i64 = 180 * 86400;
/// Otherwise: until the browser closes, and at most this long idle.
pub const SHORT_SESSION: i64 = 12 * 3600;
/// How long a setup code works.
pub const SETUP_CODE_LIFE: i64 = 24 * 3600;

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).expect("the system random source is unavailable");
    buf
}

pub fn hash_password(password: &str) -> Result<String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| anyhow::anyhow!("could not hash the password: {e}"))
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|parsed| Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
}

pub fn sha256_hex(data: &str) -> String {
    let digest = Sha256::digest(data.as_bytes());
    let mut s = String::with_capacity(64);
    for b in digest {
        let _ = write!(s, "{b:02x}");
    }
    s
}

pub fn same(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

/// A session token: 256 random bits. The database keeps only its hash.
pub fn new_token() -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random_bytes::<32>())
}

// ---- The password --------------------------------------------------------

pub fn password_hash(conn: &Connection) -> Result<Option<String>> {
    db::setting(conn, "auth.password")
}

/// Sets the password and signs every device out: whoever had the old one
/// is out too.
pub fn set_password(conn: &Connection, password: &str) -> Result<()> {
    if password.chars().count() < MIN_PASSWORD {
        anyhow::bail!("use at least {MIN_PASSWORD} characters");
    }
    store_password_hash(conn, &hash_password(password)?)
}

/// `set_password` with the slow hashing done already.
pub fn store_password_hash(conn: &Connection, hash: &str) -> Result<()> {
    db::atomic(conn, || -> Result<()> {
        db::set_setting(conn, "auth.password", hash)?;
        conn.execute("DELETE FROM sessions", [])?;
        conn.execute("DELETE FROM settings WHERE key = 'auth.setup'", [])?;
        Ok(())
    })
}

// ---- Setup codes -----------------------------------------------------------

/// A one-time code for setting the password in the browser, shown as
/// `abcd-efgh-ijkl` (60 random bits). Replaces any earlier one.
pub fn new_setup_code(conn: &Connection) -> Result<String> {
    const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let raw: String = random_bytes::<12>().iter().map(|b| LETTERS[usize::from(b % 32)] as char).collect();
    let shown = format!("{}-{}-{}", &raw[..4], &raw[4..8], &raw[8..12]);
    let stored = format!("{}:{}", db::now() + SETUP_CODE_LIFE, setup_hash(&shown));
    db::set_setting(conn, "auth.setup", &stored)?;
    Ok(shown)
}

fn setup_hash(code: &str) -> String {
    let clean: String = code.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect();
    sha256_hex(&format!("aoede-setup:{clean}"))
}

/// Whether `code` is the current, unexpired setup code.
pub fn setup_code_ok(conn: &Connection, code: &str) -> Result<bool> {
    let Some(stored) = db::setting(conn, "auth.setup")? else { return Ok(false) };
    let Some((until, hash)) = stored.split_once(':') else { return Ok(false) };
    let fresh = until.parse::<i64>().is_ok_and(|u| u > db::now());
    Ok(fresh && same(hash, &setup_hash(code)))
}

// ---- Sessions ----------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize)]
pub struct Session {
    pub id: i64,
    pub created: i64,
    pub last_seen: i64,
    pub expires: i64,
    pub long: bool,
    pub ip: String,
    pub agent: String,
}

/// Starts a session; returns the token for the cookie.
pub fn start_session(conn: &Connection, long: bool, ip: &str, agent: &str) -> Result<String> {
    let token = new_token();
    let now = db::now();
    let life = if long { LONG_SESSION } else { SHORT_SESSION };
    conn.execute(
        "INSERT INTO sessions (token_hash, created, last_seen, expires, long, ip, agent) VALUES (?1, ?2, ?2, ?3, ?4, ?5, ?6)",
        params![sha256_hex(&token), now, now + life, long, ip, agent.chars().take(300).collect::<String>()],
    )?;
    Ok(token)
}

fn session_row(r: &rusqlite::Row) -> rusqlite::Result<Session> {
    Ok(Session {
        id: r.get("id")?,
        created: r.get("created")?,
        last_seen: r.get("last_seen")?,
        expires: r.get("expires")?,
        long: r.get("long")?,
        ip: r.get("ip")?,
        agent: r.get("agent")?,
    })
}

/// The live session for a token, its expiry pushed back on use (at most
/// once a minute, to spare the database a write on every request).
pub fn session_for(conn: &Connection, token: &str, ip: &str) -> Result<Option<Session>> {
    let now = db::now();
    let found = conn
        .query_row("SELECT * FROM sessions WHERE token_hash = ?1 AND expires > ?2", params![sha256_hex(token), now], session_row)
        .optional()?;
    let Some(mut s) = found else { return Ok(None) };
    if now - s.last_seen >= 60 || s.ip != ip {
        let life = if s.long { LONG_SESSION } else { SHORT_SESSION };
        conn.execute(
            "UPDATE sessions SET last_seen = ?2, expires = ?3, ip = ?4 WHERE id = ?1",
            params![s.id, now, now + life, ip],
        )?;
        s.last_seen = now;
        s.expires = now + life;
        s.ip = ip.to_string();
    }
    Ok(Some(s))
}

pub fn sessions(conn: &Connection) -> Result<Vec<Session>> {
    let mut stmt = conn.prepare("SELECT * FROM sessions WHERE expires > ?1 ORDER BY last_seen DESC")?;
    let rows = stmt.query_map([db::now()], session_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn end_session(conn: &Connection, id: i64) -> Result<bool> {
    Ok(conn.execute("DELETE FROM sessions WHERE id = ?1", [id])? == 1)
}

/// Clears out sessions that have run out.
pub fn prune(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM sessions WHERE expires <= ?1", [db::now()])?;
    Ok(())
}

// ---- Wrong-guess limit -------------------------------------------------------

/// Slows down password guessing. Five misses are free; after that each miss
/// locks the address out for a doubling time, up to an hour. A success
/// clears it. Counted per address: there is only one account, and a lock
/// on it would let anyone keep its owner out.
#[derive(Default)]
pub struct Limiter {
    entries: Mutex<HashMap<String, Entry>>,
}

struct Entry {
    fails: u32,
    until: i64,
    last: i64,
}

const FREE_MISSES: u32 = 5;

impl Limiter {
    /// `Err(seconds)` when the address is locked out.
    pub fn check(&self, key: &str, now: i64) -> Result<(), i64> {
        match self.entries.lock().get(key) {
            Some(e) if e.until > now => Err(e.until - now),
            _ => Ok(()),
        }
    }

    pub fn fail(&self, key: &str, now: i64) {
        let mut map = self.entries.lock();
        // Forget addresses quiet for a day; bounds the map.
        map.retain(|_, e| now - e.last < 86400);
        let e = map.entry(key.to_string()).or_insert(Entry { fails: 0, until: 0, last: now });
        e.fails += 1;
        e.last = now;
        if e.fails > FREE_MISSES {
            let wait = 30i64.saturating_mul(1 << (e.fails - FREE_MISSES - 1).min(7)).min(3600);
            e.until = now + wait;
        }
    }

    pub fn clear(&self, key: &str) {
        self.entries.lock().remove(key);
    }
}

/// Reads `name=value` out of a `Cookie` header.
pub fn cookie<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    header.split(';').find_map(|part| {
        let (k, v) = part.trim().split_once('=')?;
        (k == name).then_some(v)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let dir = std::env::temp_dir().join(format!("aoede-auth-{}-{}", std::process::id(), new_token()));
        std::fs::create_dir_all(&dir).unwrap();
        db::open(&dir.join("a.db")).unwrap()
    }

    #[test]
    fn passwords() {
        let h = hash_password("correct horse").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify_password("correct horse", &h));
        assert!(!verify_password("wrong", &h));
        assert!(!verify_password("x", "not a hash"));
    }

    #[test]
    fn setting_the_password_signs_everyone_out() {
        let c = conn();
        assert!(set_password(&c, "short").is_err());
        set_password(&c, "a long enough password").unwrap();
        let token = start_session(&c, true, "1.2.3.4", "test").unwrap();
        assert!(session_for(&c, &token, "1.2.3.4").unwrap().is_some());
        assert!(session_for(&c, "nonsense", "1.2.3.4").unwrap().is_none());
        set_password(&c, "another long password").unwrap();
        assert!(session_for(&c, &token, "1.2.3.4").unwrap().is_none());
    }

    #[test]
    fn setup_codes_work_until_used_or_replaced() {
        let c = conn();
        let code = new_setup_code(&c).unwrap();
        assert_eq!(code.len(), 14);
        assert!(setup_code_ok(&c, &code).unwrap());
        assert!(setup_code_ok(&c, &code.to_uppercase().replace('-', " ")).unwrap(), "typing is forgiving");
        assert!(!setup_code_ok(&c, "abcd-efgh-ijkm").unwrap());
        let newer = new_setup_code(&c).unwrap();
        assert!(!setup_code_ok(&c, &code).unwrap(), "a new code replaces the old");
        set_password(&c, "a long enough password").unwrap();
        assert!(!setup_code_ok(&c, &newer).unwrap(), "used up by setting the password");
    }

    #[test]
    fn limiter_locks_after_five_misses() {
        let l = Limiter::default();
        for _ in 0..5 {
            l.fail("ip", 100);
            assert!(l.check("ip", 100).is_ok());
        }
        l.fail("ip", 100);
        assert_eq!(l.check("ip", 100), Err(30));
        assert!(l.check("ip", 131).is_ok());
        l.fail("ip", 131);
        assert_eq!(l.check("ip", 131), Err(60));
        l.clear("ip");
        assert!(l.check("ip", 131).is_ok());
    }

    #[test]
    fn cookies() {
        assert_eq!(cookie("a=1; aoede_session=xyz; b=2", SESSION_COOKIE), Some("xyz"));
        assert_eq!(cookie("a=1", SESSION_COOKIE), None);
    }
}
