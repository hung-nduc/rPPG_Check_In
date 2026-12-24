//! Display pairing (docs/PROTOCOL.md 15.8): the kiosk screen proves itself to the hub with a
//! token in a cookie, after Management has typed the code the screen showed.
//!
//! [`Requests`] is a pure state machine (time comes in as an argument, like `pairing.rs`);
//! the `displays` table lives next to the `devices` table in the hub's database but is a table
//! of its own, so a display token can never open `/ingest`.

use anyhow::Result;
use rusqlite::params;

use crate::security::{Devices, token_hash};

/// The cookie that carries the display token (HttpOnly; the page never sees it).
pub const COOKIE: &str = "rppg_display";
/// The cookie that lets a waiting display poll for its own request (not a credential).
pub const REQ_COOKIE: &str = "rppg_dreq";
/// A display code is valid this long.
pub const REQUEST_MS: i64 = 300_000;
/// Wrong codes typed in Management after which lookups stop for [`LOCK_MS`].
pub const MAX_WRONG: u32 = 5;
pub const LOCK_MS: i64 = 60_000;
/// Waiting requests kept at once; the oldest goes when a fifth arrives.
pub const MAX_PENDING: usize = 4;
/// An approved display has this long to pick its token up.
pub const PICKUP_MS: i64 = 60_000;
/// 400 days, the longest a browser keeps a cookie.
pub const COOKIE_MAX_AGE_S: i64 = 400 * 24 * 3600;
/// A display counts as online when it was heard from this recently (it polls every 3 s).
pub const ONLINE_MS: i64 = 15_000;

pub fn set_cookie(token: &str) -> String {
    format!("{COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={COOKIE_MAX_AGE_S}")
}

pub fn clear_cookie() -> String {
    format!("{COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0")
}

pub fn set_req_cookie(poll: &str) -> String {
    format!(
        "{REQ_COOKIE}={poll}; HttpOnly; SameSite=Strict; Path=/api/display; Max-Age={}",
        REQUEST_MS / 1000
    )
}

pub fn clear_req_cookie() -> String {
    format!("{REQ_COOKIE}=; HttpOnly; SameSite=Strict; Path=/api/display; Max-Age=0")
}

// ---------------------------------------------------------------- requests (in memory)

#[derive(Debug, Clone)]
struct Request {
    /// The secret in the display's `rppg_dreq` cookie.
    poll: String,
    code: String,
    name: String,
    address: String,
    requested_ms: i64,
    expires_ms: i64,
    /// Set by Management's approval: the token and the display's id, until the display fetches them.
    approved: Option<(String, i64, i64)>,
}

/// What Management sees of a waiting display.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Waiting {
    pub poll: String,
    pub name: String,
    pub address: String,
    pub requested_ms: i64,
    pub expires_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attempt {
    Found(Waiting),
    /// Wrong code; this many tries are left (0: the waiting displays were dropped and lookups
    /// are blocked for a minute).
    Wrong {
        left: u32,
    },
    /// Blocked after the fifth wrong code; ms to wait.
    Locked {
        wait_ms: i64,
    },
    /// Right shape but nothing is waiting.
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Poll {
    Waiting {
        code: String,
        expires_ms: i64,
    },
    /// Management approved: the token (once) and the display id.
    Approved {
        token: String,
        id: i64,
    },
    /// Unknown, expired or already collected.
    Gone,
}

#[derive(Debug, Default)]
pub struct Requests {
    list: Vec<Request>,
    wrong: u32,
    locked_until: i64,
}

impl Requests {
    fn prune(&mut self, now_ms: i64) {
        self.list.retain(|r| match &r.approved {
            None => now_ms < r.expires_ms,
            Some((_, _, at)) => now_ms < at + PICKUP_MS,
        });
    }

    pub fn pending(&mut self, now_ms: i64) -> usize {
        self.prune(now_ms);
        self.list.iter().filter(|r| r.approved.is_none()).count()
    }

    /// A new waiting request. `replace` is the poll secret of this display's earlier request,
    /// which goes. `gen_code` is called until the code differs from every waiting one. Returns
    /// the poll secret, the code and the end time.
    pub fn create(
        &mut self,
        now_ms: i64,
        replace: Option<&str>,
        poll: String,
        name: &str,
        address: &str,
        mut gen_code: impl FnMut() -> String,
    ) -> (String, String, i64) {
        self.prune(now_ms);
        if let Some(p) = replace {
            self.list.retain(|r| r.poll != p);
        }
        while self.list.len() >= MAX_PENDING {
            self.list.remove(0);
        }
        let mut code = gen_code();
        while self.list.iter().any(|r| r.code == code) {
            code = gen_code();
        }
        let expires_ms = now_ms + REQUEST_MS;
        self.list.push(Request {
            poll: poll.clone(),
            code: code.clone(),
            name: name.to_string(),
            address: address.to_string(),
            requested_ms: now_ms,
            expires_ms,
            approved: None,
        });
        (poll, code, expires_ms)
    }

    /// Management typed `code`. `eq` compares in constant time. Five wrong codes drop every
    /// waiting display and block lookups for a minute (the displays must ask again).
    pub fn attempt(&mut self, now_ms: i64, code: &str, eq: impl Fn(&str, &str) -> bool) -> Attempt {
        self.prune(now_ms);
        if now_ms < self.locked_until {
            return Attempt::Locked {
                wait_ms: self.locked_until - now_ms,
            };
        }
        // compare with every waiting code, so the time does not say which one was close
        let mut hit = None;
        for r in self.list.iter().filter(|r| r.approved.is_none()) {
            if eq(&r.code, code) {
                hit = Some(r);
            }
        }
        if let Some(r) = hit {
            self.wrong = 0;
            return Attempt::Found(Waiting {
                poll: r.poll.clone(),
                name: r.name.clone(),
                address: r.address.clone(),
                requested_ms: r.requested_ms,
                expires_ms: r.expires_ms,
            });
        }
        self.wrong += 1;
        if self.wrong >= MAX_WRONG {
            self.wrong = 0;
            self.list.retain(|r| r.approved.is_some());
            self.locked_until = now_ms + LOCK_MS;
            return Attempt::Wrong { left: 0 };
        }
        if self.list.is_empty() {
            return Attempt::None;
        }
        Attempt::Wrong {
            left: MAX_WRONG - self.wrong,
        }
    }

    /// Records the approval (single use: the code no longer matches anything afterwards).
    pub fn approve(&mut self, now_ms: i64, poll: &str, token: String, id: i64) -> bool {
        self.prune(now_ms);
        match self
            .list
            .iter_mut()
            .find(|r| r.poll == poll && r.approved.is_none())
        {
            Some(r) => {
                r.approved = Some((token, id, now_ms));
                true
            }
            None => false,
        }
    }

    /// The display polls with its `rppg_dreq` secret. An approved token is handed out once.
    pub fn poll(&mut self, now_ms: i64, poll: &str, eq: impl Fn(&str, &str) -> bool) -> Poll {
        self.prune(now_ms);
        let Some(i) = self.list.iter().position(|r| eq(&r.poll, poll)) else {
            return Poll::Gone;
        };
        if self.list[i].approved.is_some() {
            let r = self.list.remove(i);
            let (token, id, _) = r.approved.expect("checked");
            return Poll::Approved { token, id };
        }
        let r = &self.list[i];
        Poll::Waiting {
            code: r.code.clone(),
            expires_ms: r.expires_ms,
        }
    }
}

// ---------------------------------------------------------------- the displays table

pub fn label(id: i64) -> String {
    format!("k{id}")
}

/// `k7` or `7`.
pub fn parse_id(s: &str) -> Option<i64> {
    s.strip_prefix('k').unwrap_or(s).parse().ok()
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Display {
    pub id: String,
    pub name: String,
    pub address: String,
    pub created_ms: i64,
    pub last_seen_ms: Option<i64>,
    pub revoked: bool,
    /// Management asked it to go back to setup; it has not done so yet.
    pub setup_pending: bool,
    /// The one display on another machine that gets the camera picture (PROTOCOL 11).
    pub video: bool,
}

/// The kiosk page's `?w=&h=`: both whole numbers from 200 to 8000, else nothing.
pub fn screen_size(w: Option<&str>, h: Option<&str>) -> Option<(u32, u32)> {
    let side = |v: Option<&str>| v?.parse().ok().filter(|n| (200..=8000).contains(n));
    Some((side(w)?, side(h)?))
}

pub const TABLE: &str = "CREATE TABLE IF NOT EXISTS displays (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    address TEXT NOT NULL,
    token_sha256 TEXT NOT NULL UNIQUE,
    created_ms INTEGER NOT NULL,
    last_seen_ms INTEGER,
    revoked INTEGER NOT NULL DEFAULT 0,
    setup_pending INTEGER NOT NULL DEFAULT 0,
    video INTEGER NOT NULL DEFAULT 0
);";

/// Creates the table, or adds what an older hub's table does not have yet.
pub fn prepare(db: &rusqlite::Connection) -> rusqlite::Result<()> {
    db.execute_batch(TABLE)?;
    let has_video = db
        .prepare("SELECT 1 FROM pragma_table_info('displays') WHERE name = 'video'")?
        .exists([])?;
    if !has_video {
        db.execute_batch("ALTER TABLE displays ADD COLUMN video INTEGER NOT NULL DEFAULT 0")?;
    }
    Ok(())
}

impl Devices {
    /// Marks every display not yet removed as removed (`rppg-hub --forget-displays`, the hub side
    /// of a Display factory reset); returns how many. The rows stay, so Management shows them as
    /// removed, and each token stops working at its next request.
    pub fn displays_revoke_all(&self) -> Result<usize> {
        let db = self.db.lock().unwrap();
        Ok(db.execute(
            "UPDATE displays SET revoked = 1, video = 0 WHERE revoked = 0",
            [],
        )?)
    }

    /// Management's "Clear all": deletes every row, paired or removed, so all tokens stop working
    /// and the list is empty; returns how many. Ids are not used again (AUTOINCREMENT).
    pub fn displays_clear(&self) -> Result<usize> {
        let db = self.db.lock().unwrap();
        Ok(db.execute("DELETE FROM displays", [])?)
    }

    pub fn display_add(&self, name: &str, address: &str, token: &str, now_ms: i64) -> Result<i64> {
        let db = self.db.lock().unwrap();
        db.execute(
            "INSERT INTO displays (name, address, token_sha256, created_ms) VALUES (?1, ?2, ?3, ?4)",
            params![name, address, token_hash(token), now_ms],
        )?;
        Ok(db.last_insert_rowid())
    }

    /// The display this token belongs to (id, name, setup requested), unless unknown or revoked.
    pub fn display_get(&self, token: &str) -> Option<(i64, String, bool)> {
        let want = token_hash(token);
        let db = self.db.lock().unwrap();
        let (id, name, hash, revoked, pending): (i64, String, String, i64, i64) = db
            .query_row(
                "SELECT id, name, token_sha256, revoked, setup_pending FROM displays WHERE token_sha256 = ?1",
                params![want],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .ok()?;
        (crate::security::ct_eq(&hash, &want) && revoked == 0).then_some((id, name, pending != 0))
    }

    pub fn display_touch(&self, id: i64, now_ms: i64) {
        let _ = self.db.lock().unwrap().execute(
            "UPDATE displays SET last_seen_ms = ?1 WHERE id = ?2",
            params![now_ms, id],
        );
    }

    pub fn display_list(&self) -> Vec<Display> {
        let db = self.db.lock().unwrap();
        let Ok(mut st) = db.prepare(
            "SELECT id, name, address, created_ms, last_seen_ms, revoked, setup_pending, video FROM displays ORDER BY id",
        ) else {
            return vec![];
        };
        st.query_map([], |r| {
            Ok(Display {
                id: label(r.get(0)?),
                name: r.get(1)?,
                address: r.get(2)?,
                created_ms: r.get(3)?,
                last_seen_ms: r.get(4)?,
                revoked: r.get::<_, i64>(5)? != 0,
                setup_pending: r.get::<_, i64>(6)? != 0,
                video: r.get::<_, i64>(7)? != 0,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    /// True when a display with this id exists.
    pub fn display_revoke(&self, id: i64) -> bool {
        self.db
            .lock()
            .unwrap()
            .execute(
                "UPDATE displays SET revoked = 1, setup_pending = 0, video = 0 WHERE id = ?1",
                params![id],
            )
            .is_ok_and(|n| n > 0)
    }

    /// Switches the camera picture for a paired display. At most one has it: switching it on takes
    /// it from any other. False when the display is unknown or removed (then nothing changes).
    pub fn display_set_video(&self, id: i64, on: bool) -> bool {
        self.db
            .lock()
            .unwrap()
            .execute(
                "UPDATE displays SET video = (id = ?1 AND ?2)
                 WHERE (id = ?1 OR ?2)
                   AND EXISTS (SELECT 1 FROM displays WHERE id = ?1 AND revoked = 0)",
                params![id, on],
            )
            .is_ok_and(|n| n > 0)
    }

    /// Does this display have the camera picture switched on?
    pub fn display_video(&self, id: i64) -> bool {
        self.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT 1 FROM displays WHERE id = ?1 AND video = 1 AND revoked = 0",
                params![id],
                |_| Ok(()),
            )
            .is_ok()
    }

    /// Asks a paired display to go back to setup. False when it is unknown or removed.
    pub fn display_ask_setup(&self, id: i64) -> bool {
        self.db
            .lock()
            .unwrap()
            .execute(
                "UPDATE displays SET setup_pending = 1 WHERE id = ?1 AND revoked = 0",
                params![id],
            )
            .is_ok_and(|n| n > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::{ct_eq, new_code, new_token};

    fn seq(codes: &[&str]) -> impl FnMut() -> String {
        let mut it = codes
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .into_iter();
        move || it.next().expect("enough codes")
    }

    fn req(r: &mut Requests, now: i64, poll: &str, code: &str) -> String {
        r.create(now, None, poll.into(), "Display", "127.0.0.1", seq(&[code]))
            .1
    }

    #[test]
    fn code_expires_after_five_minutes() {
        let mut r = Requests::default();
        req(&mut r, 1000, "p1", "123456");
        let found =
            |r: &mut Requests, t| matches!(r.attempt(t, "123456", ct_eq), Attempt::Found(_));
        assert!(found(&mut r, 1000 + REQUEST_MS - 1));
        assert!(!found(&mut r, 1000 + REQUEST_MS));
        assert_eq!(r.poll(1000 + REQUEST_MS, "p1", ct_eq), Poll::Gone);
    }

    #[test]
    fn approval_is_single_use() {
        let mut r = Requests::default();
        req(&mut r, 0, "p1", "123456");
        let Attempt::Found(w) = r.attempt(1, "123456", ct_eq) else {
            panic!("found")
        };
        assert_eq!(
            (w.name.as_str(), w.address.as_str()),
            ("Display", "127.0.0.1")
        );
        assert!(r.approve(2, &w.poll, "TOKEN".into(), 7));
        // the code is spent, and the same request cannot be approved twice
        assert!(!matches!(r.attempt(3, "123456", ct_eq), Attempt::Found(_)));
        assert!(!r.approve(3, &w.poll, "TOKEN2".into(), 8));
        // the display collects the token once
        assert_eq!(
            r.poll(4, "p1", ct_eq),
            Poll::Approved {
                token: "TOKEN".into(),
                id: 7
            }
        );
        assert_eq!(r.poll(5, "p1", ct_eq), Poll::Gone);
    }

    #[test]
    fn an_approved_token_not_collected_is_dropped() {
        let mut r = Requests::default();
        req(&mut r, 0, "p1", "123456");
        r.approve(1, "p1", "T".into(), 1);
        assert_eq!(r.poll(1 + PICKUP_MS, "p1", ct_eq), Poll::Gone);
    }

    #[test]
    fn five_wrong_codes_drop_the_requests_and_block_for_a_minute() {
        let mut r = Requests::default();
        req(&mut r, 0, "p1", "123456");
        for left in [4, 3, 2, 1, 0] {
            assert_eq!(r.attempt(10, "000000", ct_eq), Attempt::Wrong { left });
        }
        // even the right code is refused during the block
        assert_eq!(
            r.attempt(11, "123456", ct_eq),
            Attempt::Locked {
                wait_ms: LOCK_MS - 1
            }
        );
        assert_eq!(
            r.poll(12, "p1", ct_eq),
            Poll::Gone,
            "the display must ask again"
        );
        // after the block a new request works, with a fresh count
        let t = 10 + LOCK_MS;
        req(&mut r, t, "p2", "654321");
        assert_eq!(r.attempt(t, "000000", ct_eq), Attempt::Wrong { left: 4 });
        assert!(matches!(r.attempt(t, "654321", ct_eq), Attempt::Found(_)));
    }

    #[test]
    fn nothing_waiting_is_not_found() {
        let mut r = Requests::default();
        assert_eq!(r.attempt(0, "123456", ct_eq), Attempt::None);
    }

    #[test]
    fn codes_differ_and_a_new_request_replaces_the_old_one_of_the_same_display() {
        let mut r = Requests::default();
        req(&mut r, 0, "p1", "111111");
        // a clash is redrawn
        let (_, code, _) = r.create(
            1,
            None,
            "p2".into(),
            "B",
            "127.0.0.1",
            seq(&["111111", "222222"]),
        );
        assert_eq!(code, "222222");
        // the same display asks again: its old code stops working
        r.create(
            2,
            Some("p1"),
            "p3".into(),
            "A",
            "127.0.0.1",
            seq(&["333333"]),
        );
        assert_eq!(r.poll(3, "p1", ct_eq), Poll::Gone);
        assert!(matches!(r.poll(3, "p3", ct_eq), Poll::Waiting { .. }));
        assert_eq!(r.pending(3), 2);
    }

    #[test]
    fn at_most_four_wait_at_once() {
        let mut r = Requests::default();
        for i in 0..6 {
            r.create(
                i,
                None,
                format!("p{i}"),
                "D",
                "x",
                seq(&[&format!("10000{i}")]),
            );
        }
        assert_eq!(r.pending(10), MAX_PENDING);
        assert_eq!(r.poll(10, "p0", ct_eq), Poll::Gone, "the oldest went");
        assert!(matches!(r.poll(10, "p5", ct_eq), Poll::Waiting { .. }));
    }

    #[test]
    fn waiting_shows_the_code_to_the_display() {
        let mut r = Requests::default();
        let code = new_code();
        let (poll, c, exp) = r.create(5, None, new_token(), "D", "x", || code.clone());
        assert_eq!(c, code);
        assert_eq!(
            r.poll(6, &poll, ct_eq),
            Poll::Waiting {
                code,
                expires_ms: exp
            }
        );
        assert_eq!(exp, 5 + REQUEST_MS);
    }

    #[test]
    fn display_table_stores_only_the_hash_and_revokes() {
        let path = std::env::temp_dir().join(format!("rppg-disp-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let d = Devices::open(&path).unwrap();
        let tok = new_token();
        let id = d.display_add("Kiosk", "127.0.0.1", &tok, 1000).unwrap();
        assert_eq!(d.display_get(&tok), Some((id, "Kiosk".into(), false)));
        assert_eq!(d.display_get("wrong"), None);
        // a display token is not a phone token, and the other way round
        assert_eq!(d.verify(&tok), None);
        let phone = new_token();
        d.add("S23", "SM", &phone, 1).unwrap();
        assert_eq!(d.display_get(&phone), None);
        let raw: String = rusqlite::Connection::open(&path)
            .unwrap()
            .query_row("SELECT token_sha256 FROM displays", [], |r| r.get(0))
            .unwrap();
        assert_eq!(raw, token_hash(&tok));
        d.display_touch(id, 5000);
        assert!(d.display_ask_setup(id));
        assert_eq!(d.display_get(&tok), Some((id, "Kiosk".into(), true)));
        let l = d.display_list();
        assert_eq!(l[0].id, format!("k{id}"));
        assert_eq!(l[0].last_seen_ms, Some(5000));
        assert!(l[0].setup_pending && !l[0].revoked);
        assert!(d.display_revoke(id));
        assert_eq!(d.display_get(&tok), None);
        assert!(
            !d.display_ask_setup(id),
            "a removed display cannot be asked"
        );
        assert!(d.display_list()[0].revoked);
        assert!(!d.display_revoke(999));
        assert_eq!(
            (parse_id("k7"), parse_id("7"), parse_id("x")),
            (Some(7), Some(7), None)
        );
        drop(d);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn video_is_off_by_default_and_for_one_display_only() {
        let path = std::env::temp_dir().join(format!("rppg-video-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        // a table of an older hub, without the column: it is added and the display keeps working
        let old = rusqlite::Connection::open(&path).unwrap();
        old.execute_batch(&TABLE.replace(
            "setup_pending INTEGER NOT NULL DEFAULT 0,\n    video INTEGER NOT NULL DEFAULT 0",
            "setup_pending INTEGER NOT NULL DEFAULT 0",
        ))
        .unwrap();
        old.execute(
            "INSERT INTO displays (name, address, token_sha256, created_ms) VALUES ('A', 'x', ?1, 1)",
            params![token_hash("tok-a")],
        )
        .unwrap();
        assert!(old.prepare("SELECT video FROM displays").is_err());
        drop(old);
        let d = Devices::open(&path).unwrap();
        let a = d.display_get("tok-a").unwrap().0;
        let b = d.display_add("B", "y", "tok-b", 2).unwrap();
        assert!(!d.display_video(a) && !d.display_video(b), "off by default");
        assert!(d.display_set_video(a, true));
        assert!(d.display_video(a) && !d.display_video(b));
        assert!(d.display_set_video(b, true));
        assert!(!d.display_video(a) && d.display_video(b), "it moves to B");
        assert!(d.display_set_video(a, false));
        assert!(d.display_video(b), "switching A off leaves B alone");
        assert!(!d.display_set_video(999, true));
        assert!(d.display_video(b), "an unknown display changes nothing");
        // a second start keeps the choice
        drop(d);
        let d = Devices::open(&path).unwrap();
        assert!(d.display_video(b) && d.display_list()[1].video);
        assert!(d.display_revoke(b));
        assert!(!d.display_video(b) && !d.display_list()[1].video);
        assert!(!d.display_set_video(b, true), "a removed display");
        drop(d);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn screen_size_takes_whole_numbers_from_200_to_8000() {
        let size = |w, h| screen_size(Some(w), Some(h));
        assert_eq!(size("1280", "720"), Some((1280, 720)));
        assert_eq!(size("200", "8000"), Some((200, 8000)));
        for (w, h) in [
            ("199", "720"),
            ("1280", "8001"),
            ("1280.5", "720"),
            ("-1280", "720"),
            ("", "720"),
            ("wide", "720"),
            ("99999999999", "720"),
        ] {
            assert_eq!(size(w, h), None, "{w} x {h}");
        }
        assert_eq!(screen_size(Some("1280"), None), None);
    }

    #[test]
    fn cookies_are_http_only_and_scoped() {
        let c = set_cookie("abc");
        assert!(
            c.starts_with("rppg_display=abc;")
                && c.contains("HttpOnly")
                && c.contains("SameSite=Strict")
        );
        assert!(set_req_cookie("p").contains("Path=/api/display"));
        assert!(clear_cookie().contains("Max-Age=0") && clear_req_cookie().contains("Max-Age=0"));
    }

    #[test]
    fn forget_displays_revokes_every_token() {
        let dir = std::env::temp_dir().join(format!("rppg-forget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let d = Devices::open(&dir.join("rppg.sqlite")).unwrap();
        d.display_add("Display A", "127.0.0.1", "tok-a", 1).unwrap();
        d.display_add("Display B", "127.0.0.1", "tok-b", 2).unwrap();
        assert_eq!(d.displays_revoke_all().unwrap(), 2);
        assert_eq!(d.displays_revoke_all().unwrap(), 0, "already removed");
        assert!(d.display_get("tok-a").is_none_or(|(_, _, revoked)| revoked));
        let c = d.display_add("Display C", "127.0.0.1", "tok-c", 3).unwrap();
        assert_eq!(d.displays_clear().unwrap(), 3, "removed rows go too");
        assert!(d.display_get("tok-c").is_none() && d.display_list().is_empty());
        let e = d.display_add("Display E", "127.0.0.1", "tok-e", 4).unwrap();
        assert!(e > c, "an id is never used again");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
