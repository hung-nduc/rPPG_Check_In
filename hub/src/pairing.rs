//! The pairing window of docs/PROTOCOL.md section 15.4 as a pure state machine: time comes in
//! as an argument, so tests need no clock.

/// Percent-encodes everything but letters, digits and `-._~`.
pub fn pct_encode(s: &str) -> String {
    use std::fmt::Write;
    s.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
        out
    })
}

/// The text of the QR code (section 15.4 step 3).
pub fn qr_text(host: &str, port: u16, id: &str, fp: &str, code: &str, name: &str) -> String {
    format!(
        "rppg://pair?v=1&h={host}&p={port}&id={id}&fp={fp}&c={code}&n={}",
        pct_encode(name)
    )
}

/// The QR code as an SVG picture.
pub fn qr_svg(text: &str) -> Result<String, qrcode::types::QrError> {
    let code = qrcode::QrCode::new(text.as_bytes())?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(320, 320)
        .quiet_zone(true)
        .build())
}

/// How long pairing stays open.
pub const OPEN_MS: i64 = 120_000;
/// Wrong codes after which pairing closes.
pub const MAX_WRONG: u32 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Window {
    code: String,
    expires_ms: i64,
    wrong: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Right code: pairing is closed now (single use).
    Paired,
    /// Wrong code; this many tries are left (0: pairing has just closed).
    Wrong { left: u32 },
    /// Any code after the fifth wrong one: HTTP 429 until pairing is opened again.
    LockedOut,
    /// Not open, or expired.
    Closed,
}

#[derive(Debug, Default)]
pub struct Pairing {
    window: Option<Window>,
    locked_out: bool,
    /// The kiosk screen shows the QR too (off on each open; the admin page always shows it).
    on_kiosk: bool,
}

/// What an open window shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub code: String,
    pub expires_ms: i64,
}

impl Pairing {
    /// Opens (or reopens) pairing with a fresh code.
    pub fn open(&mut self, now_ms: i64, code: String) -> Status {
        self.locked_out = false;
        self.on_kiosk = false;
        self.window = Some(Window {
            code: code.clone(),
            expires_ms: now_ms + OPEN_MS,
            wrong: 0,
        });
        Status {
            code,
            expires_ms: now_ms + OPEN_MS,
        }
    }

    pub fn close(&mut self) {
        self.window = None;
        self.on_kiosk = false;
    }

    /// Shows or hides the QR on the kiosk screen; only while open. Returns the new state.
    pub fn set_on_kiosk(&mut self, now_ms: i64, on: bool) -> bool {
        self.on_kiosk = on && self.is_open(now_ms);
        self.on_kiosk
    }

    /// True while open and the admin asked for the kiosk to show the QR.
    pub fn on_kiosk(&mut self, now_ms: i64) -> bool {
        self.on_kiosk && self.is_open(now_ms)
    }

    /// The open window, if it has not expired. An expired one is dropped.
    pub fn status(&mut self, now_ms: i64) -> Option<Status> {
        if self.window.as_ref().is_some_and(|w| now_ms >= w.expires_ms) {
            self.window = None;
        }
        self.window.as_ref().map(|w| Status {
            code: w.code.clone(),
            expires_ms: w.expires_ms,
        })
    }

    pub fn is_open(&mut self, now_ms: i64) -> bool {
        self.status(now_ms).is_some()
    }

    /// One attempt with `code`; `eq` compares in constant time.
    pub fn attempt(&mut self, now_ms: i64, code: &str, eq: impl Fn(&str, &str) -> bool) -> Outcome {
        let Some(w) = self.window.as_mut().filter(|w| now_ms < w.expires_ms) else {
            self.window = None;
            return if self.locked_out {
                Outcome::LockedOut
            } else {
                Outcome::Closed
            };
        };
        if eq(&w.code, code) {
            self.window = None;
            return Outcome::Paired;
        }
        w.wrong += 1;
        let left = MAX_WRONG - w.wrong;
        if left == 0 {
            // the fifth wrong code is still answered 401, but pairing is closed from here on
            self.window = None;
            self.locked_out = true;
        }
        Outcome::Wrong { left }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eq(a: &str, b: &str) -> bool {
        a == b
    }

    #[test]
    fn qr_text_matches_the_protocol() {
        let fp = "3fa2c1d0".to_string() + &"ab".repeat(28);
        assert_eq!(
            qr_text(
                "192.168.88.10",
                8443,
                "3fa2c1d0",
                &fp,
                "483920",
                "Kiosk PC é&1"
            ),
            format!(
                "rppg://pair?v=1&h=192.168.88.10&p=8443&id=3fa2c1d0&fp={fp}&c=483920&n=Kiosk%20PC%20%C3%A9%261"
            )
        );
        let svg = qr_svg(&qr_text("10.0.0.2", 8443, "3fa2c1d0", &fp, "483920", "hub")).unwrap();
        assert!(svg.contains("<svg"));
    }

    #[test]
    fn closed_until_opened() {
        let mut p = Pairing::default();
        assert!(!p.is_open(0));
        assert_eq!(p.attempt(0, "123456", eq), Outcome::Closed);
        let s = p.open(1000, "123456".into());
        assert_eq!(s.expires_ms, 1000 + OPEN_MS);
        assert!(p.is_open(1000));
    }

    #[test]
    fn right_code_is_single_use() {
        let mut p = Pairing::default();
        p.open(0, "123456".into());
        assert_eq!(p.attempt(10, "123456", eq), Outcome::Paired);
        assert!(!p.is_open(10));
        assert_eq!(p.attempt(11, "123456", eq), Outcome::Closed);
    }

    #[test]
    fn expires_after_120_seconds() {
        let mut p = Pairing::default();
        p.open(0, "123456".into());
        assert!(p.is_open(119_999));
        assert!(!p.is_open(120_000));
        p.open(0, "123456".into());
        assert_eq!(p.attempt(120_000, "123456", eq), Outcome::Closed);
    }

    #[test]
    fn five_wrong_codes_close_it_and_then_429() {
        let mut p = Pairing::default();
        p.open(0, "123456".into());
        for left in [4, 3, 2, 1, 0] {
            assert_eq!(p.attempt(1, "000000", eq), Outcome::Wrong { left });
        }
        assert_eq!(p.attempt(1, "000000", eq), Outcome::LockedOut);
        // even the right code is refused now
        assert_eq!(p.attempt(2, "123456", eq), Outcome::LockedOut);
        assert!(!p.is_open(2));
        // opening again clears the lock and the count
        p.open(3, "654321".into());
        assert_eq!(p.attempt(4, "000000", eq), Outcome::Wrong { left: 4 });
        assert_eq!(p.attempt(5, "654321", eq), Outcome::Paired);
    }

    #[test]
    fn close_and_reopen_gives_a_new_code() {
        let mut p = Pairing::default();
        p.open(0, "111111".into());
        p.close();
        assert_eq!(p.attempt(1, "111111", eq), Outcome::Closed);
        p.open(2, "222222".into());
        assert_eq!(p.attempt(3, "111111", eq), Outcome::Wrong { left: 4 });
    }

    #[test]
    fn kiosk_display_is_opt_in_and_ends_with_the_window() {
        let mut p = Pairing::default();
        assert!(!p.set_on_kiosk(0, true), "closed: nothing to show");
        p.open(0, "123456".into());
        assert!(!p.on_kiosk(1), "off by default");
        assert!(p.set_on_kiosk(1, true));
        assert!(p.on_kiosk(2));
        assert!(!p.on_kiosk(OPEN_MS + 1), "expired");
        p.open(OPEN_MS + 2, "654321".into());
        assert!(!p.on_kiosk(OPEN_MS + 3), "a new window starts off again");
        p.set_on_kiosk(OPEN_MS + 3, true);
        p.close();
        assert!(!p.on_kiosk(OPEN_MS + 4));
    }
}
