//! Tokens, sessions, paired devices, secrets and the access rules of docs/PROTOCOL.md 15.5.
//! The rules are pure functions so tests need no sockets.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, bail};
use axum::http::{HeaderMap, header};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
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

/// Is the caller on the hub's own side of the line: on this machine, or talking over the TLS
/// listener (8443)? A Display on another machine reaches the hub only that way, through a channel
/// pinned to the hub's certificate (docs/PROTOCOL.md 15.8). Plain HTTP from another address is
/// never local. Camera pictures have a stricter rule of their own (`shown::may_see_picture`).
pub fn local_channel(loopback: bool, via: Via) -> bool {
    loopback || via == Via::Tls
}

/// What an endpoint asks of its caller (docs/PROTOCOL.md 15.5). There is no loopback exemption:
/// the Management pages and admin APIs need a session from every address. "Local" below means
/// [`local_channel`]: this machine, or the TLS listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Anyone who can reach the port (static pages, login, `/health`).
    Open,
    /// A client on this machine or on the TLS listener, paired or not: what an unpaired Display
    /// may use to set itself up (the hub list, the pairing request, its status).
    Loopback,
    /// A valid admin session (Management).
    Admin,
    /// The kiosk page's data (MQTT `display` login, the camera picture, leaving): an admin
    /// always; Display only from a local channel with a valid display token (cookie `rppg_display`).
    Display,
    /// The pairing QR and code: an admin always; a paired Display only while pairing is open and
    /// Management ticked "Also show on the kiosk screen".
    PairingDisplay,
}

/// The one rule behind every `Access` (pure, so tests need no sockets). `on_kiosk` means pairing
/// is open and the kiosk was asked to show it; `display_token` means the request carries a valid,
/// not removed display token. `local` is [`local_channel`].
pub fn allowed(
    access: Access,
    local: bool,
    session_valid: bool,
    on_kiosk: bool,
    display_token: bool,
) -> bool {
    match access {
        Access::Open => true,
        Access::Loopback => local,
        Access::Admin => session_valid,
        Access::Display => session_valid || (local && display_token),
        Access::PairingDisplay => session_valid || (local && display_token && on_kiosk),
    }
}

/// Which MQTT login `GET /api/broker` hands out: an admin session gets `admin`; a paired Display
/// (a valid display token, from a local channel) gets the subscribe-only `display`; others nothing.
pub fn broker_role(local: bool, session_valid: bool, display_token: bool) -> Option<&'static str> {
    if session_valid {
        Some("admin")
    } else if local && display_token {
        Some("display")
    } else {
        None
    }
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
    pub(crate) db: Mutex<Connection>,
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
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )?;
        // the displays (kiosk screens) have a table of their own: a display token is not a phone token
        crate::display::prepare(&db)?;
        Ok(Self { db: Mutex::new(db) })
    }

    /// The oldest release still accepted (docs/PROTOCOL.md section 16); 0 when never set.
    pub fn min_release(&self) -> u32 {
        self.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT value FROM settings WHERE key = 'min_release'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    pub fn set_min_release(&self, release: u32) -> Result<()> {
        self.db.lock().unwrap().execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('min_release', ?1)",
            params![release.to_string()],
        )?;
        Ok(())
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

/// `display` is the kiosk page's login: it should only subscribe (kiosk/mosquitto/rppg.acl).
pub const MQTT_USERS: [&str; 5] = ["hub", "admin", "phone", "esp32", "display"];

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

// ---------------------------------------------------------------- the Management account

pub const ADMIN_FILE: &str = "admin.json";
/// The plaintext file of older hubs; read once to migrate, then deleted.
pub const OLD_ADMIN_FILE: &str = "admin.secret";
pub const DEFAULT_ADMIN: &str = "admin";
pub const MIN_PASSWORD: usize = 8;

/// The Management login as stored in `<data>/admin.json`: PBKDF2-HMAC-SHA256 of the password
/// (same helper and parameters as the technician PIN), never the password itself.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AdminAccount {
    pub user: String,
    pub salt: String,
    pub iter: u32,
    pub hash: String,
}

/// 1 to 32 characters: letters, digits and `. _ - @`.
pub fn valid_username(u: &str) -> bool {
    (1..=32).contains(&u.len())
        && u.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_@".contains(&b))
}

impl AdminAccount {
    pub fn with_salt(user: &str, password: &str, salt: &[u8; techpin::SALT_LEN]) -> Self {
        Self {
            user: user.to_string(),
            salt: STANDARD.encode(salt),
            iter: techpin::ITERATIONS,
            hash: STANDARD.encode(techpin::derive(password, salt, techpin::ITERATIONS)),
        }
    }

    pub fn new(user: &str, password: &str) -> Self {
        Self::with_salt(user, password, &random_bytes::<{ techpin::SALT_LEN }>())
    }

    /// Both the user name and the password are compared in constant time, and the hash is
    /// computed whether or not the name is right, so the answer does not say which one was wrong.
    pub fn verify(&self, user: &str, password: &str) -> bool {
        let salt = STANDARD.decode(&self.salt).unwrap_or_default();
        let h = STANDARD.encode(techpin::derive(password, &salt, self.iter));
        let (u, p) = (ct_eq(&self.user, user), ct_eq(&h, &self.hash));
        u & p
    }

    fn check(&self) -> Result<()> {
        if !valid_username(&self.user)
            || !(1000..=10_000_000).contains(&self.iter)
            || STANDARD.decode(&self.salt).is_err()
            || STANDARD.decode(&self.hash).is_err()
        {
            bail!("{ADMIN_FILE} is not a valid admin record");
        }
        Ok(())
    }
}

pub fn save_admin(dir: &Path, acct: &AdminAccount) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(ADMIN_FILE);
    crate::tls::write_private(&path, serde_json::to_string(acct)?.as_bytes())
        .with_context(|| format!("writing {}", path.display()))
}

/// How the account came to be at this start.
#[derive(Debug, PartialEq, Eq)]
pub enum AdminInit {
    /// `admin.json` was there.
    Existing,
    /// An old plaintext `admin.secret` was hashed into `admin.json` and deleted.
    Migrated,
    /// Neither file existed: a random password was made. This is the only time it exists in
    /// clear; the caller shows it once.
    Generated(String),
}

/// Reads `<data>/admin.json`, or makes it: from an old `admin.secret` (migration), or with a new
/// random password for the user `admin`.
pub fn load_or_init_admin(dir: &Path) -> Result<(AdminAccount, AdminInit)> {
    let old = dir.join(OLD_ADMIN_FILE);
    if let Ok(text) = std::fs::read_to_string(dir.join(ADMIN_FILE)) {
        let acct: AdminAccount = serde_json::from_str(&text)
            .with_context(|| format!("reading {}", dir.join(ADMIN_FILE).display()))?;
        acct.check()?;
        // a leftover plaintext copy would defeat the hash
        let _ = std::fs::remove_file(&old);
        return Ok((acct, AdminInit::Existing));
    }
    std::fs::create_dir_all(dir)?;
    let old_pw = std::fs::read_to_string(&old)
        .map(|t| t.trim().to_string())
        .unwrap_or_default();
    if !old_pw.is_empty() {
        let acct = AdminAccount::new(DEFAULT_ADMIN, &old_pw);
        save_admin(dir, &acct)?;
        std::fs::remove_file(&old).with_context(|| format!("deleting {}", old.display()))?;
        return Ok((acct, AdminInit::Migrated));
    }
    let pw = random_alnum(20);
    let acct = AdminAccount::new(DEFAULT_ADMIN, &pw);
    save_admin(dir, &acct)?;
    Ok((acct, AdminInit::Generated(pw)))
}

/// Wrong logins from one address before it must wait, and how long.
pub const LOGIN_MAX_WRONG: u32 = 5;
pub const LOGIN_LOCK_MS: i64 = 60_000;
/// A count of wrong logins is forgotten after this long without another.
const LOGIN_FORGET_MS: i64 = 600_000;

fn norm_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(a) => a.to_ipv4_mapped().map_or(IpAddr::V6(a), IpAddr::V4),
        v4 => v4,
    }
}

/// Per-address brake on password guessing: 5 wrong logins lock that address for 60 s.
#[derive(Default)]
pub struct LoginLimiter {
    /// address -> (wrong so far, locked until, last wrong), in ms
    map: HashMap<IpAddr, (u32, i64, i64)>,
}

impl LoginLimiter {
    /// Milliseconds this address still has to wait, if it is locked.
    pub fn wait_ms(&self, ip: IpAddr, now_ms: i64) -> Option<i64> {
        let (_, until, _) = *self.map.get(&norm_ip(ip))?;
        (until > now_ms).then_some(until - now_ms)
    }

    pub fn failed(&mut self, ip: IpAddr, now_ms: i64) {
        self.map
            .retain(|_, (_, until, last)| *until > now_ms || now_ms - *last < LOGIN_FORGET_MS);
        let e = self.map.entry(norm_ip(ip)).or_insert((0, 0, now_ms));
        e.0 += 1;
        e.2 = now_ms;
        if e.0 >= LOGIN_MAX_WRONG {
            *e = (0, now_ms + LOGIN_LOCK_MS, now_ms);
        }
    }

    pub fn succeeded(&mut self, ip: IpAddr) {
        self.map.remove(&norm_ip(ip));
    }
}

// ---------------------------------------------------------------- the whole

/// What `main` sets up once.
pub struct SecConfig {
    pub identity: Identity,
    pub name: String,
    /// The Management login (hash only).
    pub admin: AdminAccount,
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
    /// Displays waiting for Management's approval (docs/PROTOCOL.md 15.8).
    pub displays: Mutex<crate::display::Requests>,
    /// Each paired display's window size (w, h), as its kiosk page last said (PROTOCOL 15.8).
    pub screens: Mutex<std::collections::HashMap<i64, (u32, u32)>>,
    sessions: Mutex<Sessions>,
    limiter: Mutex<LoginLimiter>,
    /// Device ids revoked now, for live `/ingest` links to close on.
    pub revoked: broadcast::Sender<i64>,
}

impl Default for Security {
    fn default() -> Self {
        Self {
            cfg: OnceLock::new(),
            tech_pin: Mutex::new(None),
            pairing: Mutex::new(Pairing::default()),
            displays: Mutex::new(crate::display::Requests::default()),
            screens: Mutex::default(),
            sessions: Mutex::new(Sessions::default()),
            limiter: Mutex::new(LoginLimiter::default()),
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

    /// The PIN record as `{"salt","iter","hash"}`, or null: what the pairing answer carries.
    pub fn tech_pin_object(&self) -> serde_json::Value {
        self.tech_pin_payload()["pin"].clone()
    }

    /// How many phones are paired (not revoked).
    pub fn paired_phones(&self) -> usize {
        self.cfg().map_or(0, |c| {
            c.devices.list().iter().filter(|d| !d.revoked).count()
        })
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

    /// Is this the Management user name and password? (100 000 PBKDF2 rounds: call it off the
    /// async threads.)
    pub fn check_login(&self, user: &str, password: &str) -> bool {
        self.cfg().is_some_and(|c| c.admin.verify(user, password))
    }

    /// How long this address must wait before its next login attempt, if it is locked.
    pub fn login_wait_ms(&self, ip: IpAddr, now_ms: i64) -> Option<i64> {
        self.limiter.lock().unwrap().wait_ms(ip, now_ms)
    }

    pub fn login_failed(&self, ip: IpAddr, now_ms: i64) {
        self.limiter.lock().unwrap().failed(ip, now_ms);
    }

    pub fn login_succeeded(&self, ip: IpAddr) {
        self.limiter.lock().unwrap().succeeded(ip);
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

    /// The display behind the request's `rppg_display` cookie: (id, name, setup requested).
    pub fn display_for(&self, headers: &HeaderMap) -> Option<(i64, String, bool)> {
        let cfg = self.cfg()?;
        cfg.devices
            .display_get(cookie_value(headers, crate::display::COOKIE)?)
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
    fn access_rules_have_no_loopback_exemption() {
        use Access::*;
        // Management: a session, from any address
        assert!(!allowed(Admin, true, false, false, false));
        assert!(
            !allowed(Admin, true, false, true, true),
            "a display token is not a session"
        );
        assert!(!allowed(Admin, false, false, false, false));
        assert!(allowed(Admin, true, true, false, false));
        assert!(allowed(Admin, false, true, false, false));
        // an unpaired loopback client: only what is open or loopback-only
        assert!(allowed(Open, false, false, false, false));
        assert!(allowed(Loopback, true, false, false, false));
        assert!(!allowed(Loopback, false, false, false, false));
        assert!(!allowed(Display, true, false, false, false));
        assert!(!allowed(PairingDisplay, true, false, true, false));
        // a paired Display: its own data, from this machine only
        assert!(allowed(Display, true, false, false, true));
        assert!(!allowed(Display, false, false, false, true));
        // the pairing QR only while Management shows it on the kiosk
        assert!(allowed(PairingDisplay, true, false, true, true));
        assert!(!allowed(PairingDisplay, true, false, false, true));
        assert!(!allowed(PairingDisplay, false, false, true, true));
        assert!(allowed(PairingDisplay, false, true, false, false));
        // MQTT login by role
        // the TLS listener counts as local, plain HTTP from another address does not
        assert!(local_channel(true, Via::Plain));
        assert!(local_channel(true, Via::Tls));
        assert!(local_channel(false, Via::Tls));
        assert!(!local_channel(false, Via::Plain));
        assert_eq!(
            broker_role(local_channel(false, Via::Tls), false, true),
            Some("display")
        );
        assert_eq!(
            broker_role(local_channel(false, Via::Plain), false, true),
            None
        );
        assert_eq!(broker_role(true, true, false), Some("admin"));
        assert_eq!(broker_role(false, true, false), Some("admin"));
        assert_eq!(broker_role(true, false, true), Some("display"));
        assert_eq!(
            broker_role(true, false, false),
            None,
            "no display login without a token"
        );
        assert_eq!(broker_role(false, false, true), None);
        assert_eq!(broker_role(false, false, false), None);
        assert!(crate::shown::is_loopback("127.0.0.1".parse().unwrap()));
        assert!(crate::shown::is_loopback("::1".parse().unwrap()));
        assert!(crate::shown::is_loopback(
            "::ffff:127.0.0.1".parse().unwrap()
        ));
        assert!(!crate::shown::is_loopback("192.168.88.10".parse().unwrap()));
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("rppg-adm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn admin_account_hash_and_verify() {
        let salt = [7u8; techpin::SALT_LEN];
        let a = AdminAccount::with_salt("admin", "correct horse", &salt);
        assert!(a.verify("admin", "correct horse"));
        assert!(!a.verify("admin", "correct horsE"));
        assert!(!a.verify("root", "correct horse"));
        assert!(!a.verify("", ""));
        let text = serde_json::to_string(&a).unwrap();
        assert!(!text.contains("correct horse"));
        assert_eq!(a.iter, 100_000);
        // fresh salts
        assert_ne!(
            AdminAccount::new("a", "pw").salt,
            AdminAccount::new("a", "pw").salt
        );
        assert!(valid_username("admin") && valid_username("Dr.Lee-2@lab"));
        for bad in ["", "a b", "x:y", &"a".repeat(33), "é"] {
            assert!(!valid_username(bad), "{bad}");
        }
    }

    #[test]
    fn first_start_makes_a_hashed_account() {
        let dir = tmp("first");
        let (a, init) = load_or_init_admin(&dir).unwrap();
        let AdminInit::Generated(pw) = init else {
            panic!("expected a generated password")
        };
        assert_eq!(pw.len(), 20);
        assert_eq!(a.user, "admin");
        assert!(a.verify("admin", &pw));
        let file = std::fs::read_to_string(dir.join(ADMIN_FILE)).unwrap();
        assert!(!file.contains(&pw), "the password is not on disk");
        assert!(!dir.join(OLD_ADMIN_FILE).exists());
        // the second start reads it back and makes no new password
        let (b, init) = load_or_init_admin(&dir).unwrap();
        assert_eq!(init, AdminInit::Existing);
        assert_eq!(a, b);
        // a broken file is an error, not a silent reset
        std::fs::write(dir.join(ADMIN_FILE), "{").unwrap();
        assert!(load_or_init_admin(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_plaintext_secret_is_migrated_and_deleted() {
        let dir = tmp("migrate");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(OLD_ADMIN_FILE), "OldPassw0rd\n").unwrap();
        let (a, init) = load_or_init_admin(&dir).unwrap();
        assert_eq!(init, AdminInit::Migrated);
        assert!(a.verify("admin", "OldPassw0rd"));
        assert!(!dir.join(OLD_ADMIN_FILE).exists());
        assert!(dir.join(ADMIN_FILE).exists());
        assert!(
            !std::fs::read_to_string(dir.join(ADMIN_FILE))
                .unwrap()
                .contains("OldPassw0rd")
        );
        // a stale plaintext copy next to an admin.json is removed too
        std::fs::write(dir.join(OLD_ADMIN_FILE), "x").unwrap();
        assert_eq!(load_or_init_admin(&dir).unwrap().1, AdminInit::Existing);
        assert!(!dir.join(OLD_ADMIN_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn five_wrong_logins_lock_an_address_for_a_minute() {
        let mut l = LoginLimiter::default();
        let ip: IpAddr = "192.168.88.5".parse().unwrap();
        let other: IpAddr = "192.168.88.6".parse().unwrap();
        for i in 0..4 {
            l.failed(ip, 1000 + i);
            assert_eq!(l.wait_ms(ip, 1000 + i), None);
        }
        l.failed(ip, 1004);
        assert_eq!(l.wait_ms(ip, 1004), Some(LOGIN_LOCK_MS));
        assert_eq!(l.wait_ms(ip, 1004 + LOGIN_LOCK_MS - 1), Some(1));
        assert_eq!(l.wait_ms(ip, 1004 + LOGIN_LOCK_MS), None);
        assert_eq!(l.wait_ms(other, 1005), None, "another address is not held");
        // a right login clears the count; an IPv4-mapped address is the same peer
        l.failed(other, 0);
        l.succeeded("::ffff:192.168.88.6".parse().unwrap());
        for i in 0..4 {
            l.failed(other, 2000 + i);
        }
        assert_eq!(l.wait_ms(other, 2004), None);
        // old wrong logins are forgotten
        l.failed(other, 2004 + LOGIN_FORGET_MS + 1);
        assert_eq!(l.wait_ms(other, 2004 + LOGIN_FORGET_MS + 1), None);
    }

    #[test]
    fn secrets_files() {
        let dir = tmp("secrets");
        let a = MqttSecrets::load_or_create(&dir).unwrap();
        for u in MQTT_USERS {
            assert_eq!(a.password(u).unwrap().len(), 24);
        }
        assert!(a.password("display").is_some());
        let b = MqttSecrets::load_or_create(&dir).unwrap();
        assert_eq!(a.password("hub"), b.password("hub"));
        // an older file without `display` gets one added, the others stay
        let old: String = a
            .users
            .iter()
            .filter(|(u, _)| u != "display")
            .map(|(u, p)| format!("{u}:{p}\n"))
            .collect();
        std::fs::write(dir.join("mqtt.secrets"), old).unwrap();
        let c = MqttSecrets::load_or_create(&dir).unwrap();
        assert_eq!(c.password("phone"), a.password("phone"));
        assert!(c.password("display").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
