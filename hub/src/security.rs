//! Tokens, sessions, paired devices, secrets and the access rules of docs/PROTOCOL.md 15.5.
//! The rules are pure functions so tests need no sockets.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result};
use axum::http::{HeaderMap, header};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::broadcast;

use crate::pairing::Pairing;
use crate::techpin::{self, PinRecord};
use crate::tls::{Identity, hex};

pub const COOKIE: &str = "rppg_session";
/// 12 hours.
pub const SESSION_MS: i64 = 12 * 3600 * 1000;

/// Which listener a request came in on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Plain,
    Tls,
}

// ---------------------------------------------------------------- small helpers

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("system random numbers");
    b
}

/// 32 random bytes, base64url without padding (43 characters).
pub fn new_token() -> String {
    URL_SAFE_NO_PAD.encode(random_bytes::<32>())
}

/// `n` random letters and digits.
pub fn random_alnum(n: usize) -> String {
    const SET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut out = String::with_capacity(n);
    while out.len() < n {
        for b in random_bytes::<32>() {
            // 256 = 4 * 64, the set has 56 symbols: reject the top to stay uniform
            if (b as usize) < SET.len() * (256 / SET.len()) && out.len() < n {
                out.push(SET[b as usize % SET.len()] as char);
            }
        }
    }
    out
}

/// A pairing code: six digits.
pub fn new_code() -> String {
    loop {
        let n = u32::from_le_bytes(random_bytes::<4>());
        if n < 4_000_000_000 {
            return format!("{:06}", n % 1_000_000);
        }
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

/// What the `devices` table and the session map keep instead of the secret itself.
pub fn token_hash(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

/// Constant-time equality (the length may leak, the content does not).
pub fn ct_eq(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, rest) = v.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then_some(rest.trim())
        .filter(|t| !t.is_empty())
}

pub fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == name).then_some(v)
        })
}

pub fn set_cookie(token: &str) -> String {
    format!(
        "{COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}",
        SESSION_MS / 1000
    )
}

pub fn clear_cookie() -> String {
    format!("{COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0")
}

// ---------------------------------------------------------------- rules

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IngestDecision {
    Allow,
    /// 401: a token is needed and it is missing, unknown or revoked.
    Unauthorized,
    /// 403: not on this port.
    Forbidden,
}

/// Who may open `/ingest` (15.2 and 15.5). Loopback always; `allow_unpaired` everyone; on the
/// plain port nobody else; on the TLS port a valid token.
pub fn ingest_rule(
    loopback: bool,
    via: Via,
    allow_unpaired: bool,
    token_valid: bool,
) -> IngestDecision {
    if loopback || allow_unpaired {
        return IngestDecision::Allow;
    }
    match via {
        Via::Plain => IngestDecision::Forbidden,
        Via::Tls if token_valid => IngestDecision::Allow,
        Via::Tls => IngestDecision::Unauthorized,
    }
}

/// Management pages and admin APIs: loopback, or a valid session.
pub fn is_admin(loopback: bool, session_valid: bool) -> bool {
    loopback || session_valid
}

// ---------------------------------------------------------------- sessions

/// Admin sessions, in memory. Keyed by the hash of the cookie value.
#[derive(Default)]
pub struct Sessions {
    map: HashMap<String, i64>,
}

impl Sessions {
    /// Starts a session and returns the cookie value.
    pub fn create(&mut self, now_ms: i64) -> String {
        self.map.retain(|_, exp| *exp > now_ms);
        let token = new_token();
        self.map.insert(token_hash(&token), now_ms + SESSION_MS);
        token
    }

    pub fn valid(&mut self, token: &str, now_ms: i64) -> bool {
        let key = token_hash(token);
        match self.map.get(&key) {
            Some(exp) if *exp > now_ms => true,
            Some(_) => {
                self.map.remove(&key);
                false
            }
            None => false,
        }
    }

    pub fn remove(&mut self, token: &str) {
        self.map.remove(&token_hash(token));
    }
}

// ---------------------------------------------------------------- devices

#[derive(Debug, Clone, serde::Serialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub model: String,
    pub created_ms: i64,
    pub last_seen_ms: Option<i64>,
    pub revoked: bool,
}

pub fn device_label(id: i64) -> String {
    format!("d{id}")
}

/// `d7` or `7`.
pub fn parse_device_id(s: &str) -> Option<i64> {
    s.strip_prefix('d').unwrap_or(s).parse().ok()
}

/// The `devices` table in the hub's database.
pub struct Devices {
    db: Mutex<Connection>,
}

impl Devices {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS devices (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                model TEXT NOT NULL,
                token_sha256 TEXT NOT NULL UNIQUE,
                created_ms INTEGER NOT NULL,
                last_seen_ms INTEGER,
                revoked INTEGER NOT NULL DEFAULT 0
            );",
        )?;
        Ok(Self { db: Mutex::new(db) })
    }

    pub fn add(&self, name: &str, model: &str, token: &str, now_ms: i64) -> Result<i64> {
        let db = self.db.lock().unwrap();
        db.execute(
            "INSERT INTO devices (name, model, token_sha256, created_ms) VALUES (?1, ?2, ?3, ?4)",
            params![name, model, token_hash(token), now_ms],
        )?;
        Ok(db.last_insert_rowid())
    }

    /// The device this token belongs to, unless it is unknown or revoked.
    pub fn verify(&self, token: &str) -> Option<i64> {
        let want = token_hash(token);
        let db = self.db.lock().unwrap();
        let (id, hash, revoked): (i64, String, i64) = db
            .query_row(
                "SELECT id, token_sha256, revoked FROM devices WHERE token_sha256 = ?1",
                params![want],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok()?;
        (ct_eq(&hash, &want) && revoked == 0).then_some(id)
    }

    pub fn touch(&self, id: i64, now_ms: i64) {
        let _ = self.db.lock().unwrap().execute(
            "UPDATE devices SET last_seen_ms = ?1 WHERE id = ?2",
            params![now_ms, id],
        );
    }

    pub fn list(&self) -> Vec<Device> {
        let db = self.db.lock().unwrap();
        let Ok(mut st) = db.prepare(
            "SELECT id, name, model, created_ms, last_seen_ms, revoked FROM devices ORDER BY id",
        ) else {
            return vec![];
        };
        st.query_map([], |r| {
            Ok(Device {
                id: device_label(r.get(0)?),
                name: r.get(1)?,
                model: r.get(2)?,
                created_ms: r.get(3)?,
                last_seen_ms: r.get(4)?,
                revoked: r.get::<_, i64>(5)? != 0,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    /// True when a device with this id exists.
    pub fn revoke(&self, id: i64) -> bool {
        self.db
            .lock()
            .unwrap()
            .execute("UPDATE devices SET revoked = 1 WHERE id = ?1", params![id])
            .is_ok_and(|n| n > 0)
    }
}

// ---------------------------------------------------------------- secrets

/// `<data>/mqtt.secrets`: one `user:password` per line.
#[derive(Debug, Clone, Default)]
pub struct MqttSecrets {
    pub users: Vec<(String, String)>,
}

pub const MQTT_USERS: [&str; 4] = ["hub", "admin", "phone", "esp32"];

impl MqttSecrets {
    pub fn parse(text: &str) -> Self {
        let users = text
            .lines()
            .filter_map(|l| {
                let (u, p) = l.trim().split_once(':')?;
                (!u.is_empty() && !p.is_empty()).then(|| (u.to_string(), p.to_string()))
            })
            .collect();
        Self { users }
    }

    /// Reads the file, or makes it (and adds any missing user to an old one).
    pub fn load_or_create(dir: &Path) -> Result<Self> {
        let path = dir.join("mqtt.secrets");
        let mut s = std::fs::read_to_string(&path)
            .map(|t| Self::parse(&t))
            .unwrap_or_default();
        let before = s.users.len();
        for u in MQTT_USERS {
            if s.password(u).is_none() {
                s.users.push((u.to_string(), random_alnum(24)));
            }
        }
        if s.users.len() != before || !path.exists() {
            std::fs::create_dir_all(dir)?;
            crate::tls::write_private(&path, s.to_text().as_bytes())?;
        }
        Ok(s)
    }

    pub fn to_text(&self) -> String {
        self.users
            .iter()
            .map(|(u, p)| format!("{u}:{p}\n"))
            .collect()
    }

    pub fn password(&self, user: &str) -> Option<&str> {
        self.users
            .iter()
            .find(|(u, _)| u == user)
            .map(|(_, p)| p.as_str())
    }
}

/// The admin password: the environment, else `<data>/admin.secret` (made on the first start).
pub fn admin_password(dir: &Path, from_env: Option<String>) -> Result<String> {
    if let Some(p) = from_env.filter(|p| !p.is_empty()) {
        return Ok(p);
    }
    let path = dir.join("admin.secret");
    if let Ok(t) = std::fs::read_to_string(&path) {
        let t = t.trim().to_string();
        if !t.is_empty() {
            return Ok(t);
        }
    }
    std::fs::create_dir_all(dir)?;
    let p = random_alnum(20);
    crate::tls::write_private(&path, format!("{p}\n").as_bytes())
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(p)
}

// ---------------------------------------------------------------- the whole

/// What `main` sets up once.
pub struct SecConfig {
    pub identity: Identity,
    pub name: String,
    pub admin_password: String,
    pub mqtt: MqttSecrets,
    pub devices: Devices,
    pub allow_unpaired: bool,
    pub tls_port: u16,
    /// The data directory (`tech_pin.json` lives here).
    pub data_dir: std::path::PathBuf,
}

/// Security state inside `App`. Until `configure` runs (tests, `App::new` alone) nobody but
/// loopback is let in and there is no pairing.
pub struct Security {
    cfg: OnceLock<SecConfig>,
    tech_pin: Mutex<Option<PinRecord>>,
    pub pairing: Mutex<Pairing>,
    sessions: Mutex<Sessions>,
    /// Device ids revoked now, for live `/ingest` links to close on.
    pub revoked: broadcast::Sender<i64>,
}

impl Default for Security {
    fn default() -> Self {
        Self {
            cfg: OnceLock::new(),
            tech_pin: Mutex::new(None),
            pairing: Mutex::new(Pairing::default()),
            sessions: Mutex::new(Sessions::default()),
            revoked: broadcast::channel(16).0,
        }
    }
}

impl Security {
    pub fn configure(&self, cfg: SecConfig) {
        *self.tech_pin.lock().unwrap() = techpin::load(&cfg.data_dir);
        let _ = self.cfg.set(cfg);
    }

    /// Is a technician PIN set?
    pub fn tech_pin_set(&self) -> bool {
        self.tech_pin.lock().unwrap().is_some()
    }

    /// The `rppg/ctrl/phone_pin` payload for the PIN as it is now.
    pub fn tech_pin_payload(&self) -> serde_json::Value {
        PinRecord::payload(self.tech_pin.lock().unwrap().as_ref())
    }

    /// Stores a new PIN (hash only). Errors: not set up, bad PIN, file not writable.
    pub fn set_tech_pin(&self, pin: &str) -> Result<()> {
        let cfg = self.cfg().context("security is not set up")?;
        let rec = PinRecord::new(pin)?;
        techpin::save(&cfg.data_dir, &rec)?;
        *self.tech_pin.lock().unwrap() = Some(rec);
        Ok(())
    }

    pub fn clear_tech_pin(&self) -> Result<()> {
        let cfg = self.cfg().context("security is not set up")?;
        techpin::clear(&cfg.data_dir)?;
        *self.tech_pin.lock().unwrap() = None;
        Ok(())
    }

    pub fn cfg(&self) -> Option<&SecConfig> {
        self.cfg.get()
    }

    pub fn allow_unpaired(&self) -> bool {
        self.cfg().is_some_and(|c| c.allow_unpaired)
    }

    pub fn pairing_open(&self, now_ms: i64) -> bool {
        self.pairing.lock().unwrap().is_open(now_ms)
    }

    pub fn pairing_on_kiosk(&self, now_ms: i64) -> bool {
        self.pairing.lock().unwrap().on_kiosk(now_ms)
    }

    pub fn check_password(&self, given: &str) -> bool {
        self.cfg().is_some_and(|c| ct_eq(&c.admin_password, given))
    }

    pub fn login(&self, now_ms: i64) -> String {
        self.sessions.lock().unwrap().create(now_ms)
    }

    pub fn logout(&self, token: &str) {
        self.sessions.lock().unwrap().remove(token);
    }

    pub fn session_valid(&self, headers: &HeaderMap, now_ms: i64) -> bool {
        cookie_value(headers, COOKIE)
            .is_some_and(|t| self.sessions.lock().unwrap().valid(t, now_ms))
    }

    /// The device behind the request's bearer token.
    pub fn device_for(&self, headers: &HeaderMap) -> Option<i64> {
        let cfg = self.cfg()?;
        cfg.devices.verify(bearer(headers)?)
    }

    pub fn revoke(&self, id: i64) -> bool {
        let Some(cfg) = self.cfg() else { return false };
        let found = cfg.devices.revoke(id);
        if found {
            let _ = self.revoked.send(id);
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn tokens_are_43_url_safe_characters() {
        let t = new_token();
        assert_eq!(t.len(), 43);
        assert!(
            t.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
        assert_ne!(t, new_token());
    }

    #[test]
    fn hashing_and_comparison() {
        // sha256("abc")
        assert_eq!(
            token_hash("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(ct_eq("secret", "secret"));
        assert!(!ct_eq("secret", "secreT"));
        assert!(!ct_eq("secret", "secre"));
    }

    #[test]
    fn codes_and_passwords_have_the_right_shape() {
        for _ in 0..50 {
            let c = new_code();
            assert_eq!(c.len(), 6);
            assert!(c.chars().all(|c| c.is_ascii_digit()));
        }
        assert_eq!(random_alnum(20).len(), 20);
    }

    #[test]
    fn devices_verify_touch_revoke() {
        let path = std::env::temp_dir().join(format!("rppg-dev-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let d = Devices::open(&path).unwrap();
        let tok = new_token();
        let id = d.add("S23", "SM-S911U", &tok, 1000).unwrap();
        assert_eq!(d.verify(&tok), Some(id));
        assert_eq!(d.verify("wrong"), None);
        // only the hash is stored
        let raw: String = Connection::open(&path)
            .unwrap()
            .query_row("SELECT token_sha256 FROM devices", [], |r| r.get(0))
            .unwrap();
        assert_eq!(raw, token_hash(&tok));
        d.touch(id, 5000);
        let l = d.list();
        assert_eq!(l[0].id, format!("d{id}"));
        assert_eq!(l[0].last_seen_ms, Some(5000));
        assert!(!l[0].revoked);
        assert!(d.revoke(id));
        assert_eq!(d.verify(&tok), None);
        assert!(d.list()[0].revoked);
        assert!(!d.revoke(999));
        assert_eq!(parse_device_id("d7"), Some(7));
        assert_eq!(parse_device_id("7"), Some(7));
        assert_eq!(parse_device_id("x"), None);
        drop(d);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn session_expires_after_12_hours() {
        let mut s = Sessions::default();
        let t = s.create(1000);
        assert!(s.valid(&t, 1000));
        assert!(s.valid(&t, 1000 + SESSION_MS - 1));
        assert!(!s.valid(&t, 1000 + SESSION_MS));
        assert!(!s.valid(&t, 1001), "an expired session stays gone");
        let t2 = s.create(0);
        s.remove(&t2);
        assert!(!s.valid(&t2, 1));
        assert!(!s.valid("made-up", 1));
    }

    #[test]
    fn cookie_and_header_parsing() {
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("a=1; rppg_session=abc; b=2"),
        );
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer tok123"),
        );
        assert_eq!(cookie_value(&h, COOKIE), Some("abc"));
        assert_eq!(cookie_value(&h, "c"), None);
        assert_eq!(bearer(&h), Some("tok123"));
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Basic xyz"));
        assert_eq!(bearer(&h), None);
        let c = set_cookie("abc");
        assert!(
            c.contains("HttpOnly") && c.contains("SameSite=Strict") && c.contains("Max-Age=43200")
        );
        assert!(clear_cookie().contains("Max-Age=0"));
    }

    #[test]
    fn ingest_rules() {
        use IngestDecision::*;
        // loopback is always let in, on both ports
        assert_eq!(ingest_rule(true, Via::Plain, false, false), Allow);
        assert_eq!(ingest_rule(true, Via::Tls, false, false), Allow);
        // a peer on the plain port is refused, even with a token
        assert_eq!(ingest_rule(false, Via::Plain, false, true), Forbidden);
        // on TLS the token decides
        assert_eq!(ingest_rule(false, Via::Tls, false, true), Allow);
        assert_eq!(ingest_rule(false, Via::Tls, false, false), Unauthorized);
        // debugging switch
        assert_eq!(ingest_rule(false, Via::Plain, true, false), Allow);
        assert_eq!(ingest_rule(false, Via::Tls, true, false), Allow);
    }

    #[test]
    fn management_rule_and_loopback() {
        assert!(is_admin(true, false));
        assert!(is_admin(false, true));
        assert!(!is_admin(false, false));
        assert!(crate::shown::is_loopback("127.0.0.1".parse().unwrap()));
        assert!(crate::shown::is_loopback("::1".parse().unwrap()));
        assert!(crate::shown::is_loopback(
            "::ffff:127.0.0.1".parse().unwrap()
        ));
        assert!(!crate::shown::is_loopback("192.168.88.10".parse().unwrap()));
    }

    #[test]
    fn secrets_files() {
        let dir = std::env::temp_dir().join(format!("rppg-sec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = MqttSecrets::load_or_create(&dir).unwrap();
        for u in MQTT_USERS {
            assert_eq!(a.password(u).unwrap().len(), 24);
        }
        let b = MqttSecrets::load_or_create(&dir).unwrap();
        assert_eq!(a.password("hub"), b.password("hub"));
        let p = admin_password(&dir, None).unwrap();
        assert_eq!(p.len(), 20);
        assert_eq!(admin_password(&dir, None).unwrap(), p);
        assert_eq!(
            admin_password(&dir, Some("fromenv".into())).unwrap(),
            "fromenv"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
