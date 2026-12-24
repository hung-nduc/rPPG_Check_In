//! The number the kiosk shows (docs/PROTOCOL.md, `rppg/hub/hr`, `shown`) and the phone's newest
//! heart rate, plus the camera preview rule (section 11). All the decisions are pure functions.

use serde_json::{Value, json};

use crate::signal;

/// A phone reading older than this is `null` in the payload.
pub const PHONE_MAX_AGE_MS: i64 = 3000;
/// The preview ends at most this long after the hub received the config that switched it on.
pub const PREVIEW_MAX_MS: i64 = 10 * 60 * 1000;

/// The newest `rppg/phone/hr` message, with the hub time it arrived.
#[derive(Debug, Clone, PartialEq)]
pub struct PhoneReading {
    pub bpm: Option<f64>,
    pub snr_db: Option<f64>,
    pub quality: String,
    pub recv_ms: i64,
}

impl PhoneReading {
    pub fn from_json(v: &Value, recv_ms: i64) -> Self {
        let snr_db = v["snr_db"].as_f64();
        Self {
            bpm: v["bpm"].as_f64(),
            snr_db,
            quality: v["quality"]
                .as_str()
                .map_or_else(|| signal::quality(snr_db).to_string(), str::to_string),
            recv_ms,
        }
    }

    /// The reading as a side, or None if it is older than 3 s or has no bpm.
    pub fn side(&self, now_ms: i64) -> Option<Side> {
        let age = now_ms - self.recv_ms;
        (age <= PHONE_MAX_AGE_MS && self.bpm.is_some()).then(|| Side {
            bpm: self.bpm,
            snr_db: self.snr_db,
            quality: self.quality.clone(),
        })
    }

    /// The `phone` field of `rppg/hub/hr`.
    pub fn json(&self, now_ms: i64) -> Value {
        match self.side(now_ms) {
            None => Value::Null,
            Some(s) => json!({
                "bpm": s.bpm.map(round1),
                "snr_db": s.snr_db.map(round2),
                "quality": s.quality,
                "age_s": round1(((now_ms - self.recv_ms).max(0)) as f64 / 1000.0),
            }),
        }
    }
}

/// One side's estimate as the combination sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Side {
    pub bpm: Option<f64>,
    pub snr_db: Option<f64>,
    pub quality: String,
}

impl Side {
    /// Counts in a weighted combination: it has a bpm and is not weak.
    fn counts(&self) -> bool {
        self.bpm.is_some() && self.quality != "weak"
    }
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}
fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn rank(q: &str) -> u8 {
    match q {
        "good" => 2,
        "fair" => 1,
        _ => 0,
    }
}

fn worse<'a>(a: &'a str, b: &'a str) -> &'a str {
    if rank(a) <= rank(b) { a } else { b }
}

/// The `shown` field's content.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub bpm: Option<f64>,
    pub quality: String,
    pub source: String,
    /// The hub's share (0 to 1); None when nothing could be shown from a weighted source.
    pub hub_share: Option<f64>,
}

impl Shown {
    pub fn json(&self) -> Value {
        json!({
            "bpm": self.bpm.map(round1),
            "quality": self.quality,
            "source": self.source,
            "hub_share": self.hub_share.map(round2),
        })
    }
}

/// `source` is `kiosk_source` from the config (`hub`, `phone`, `quality`, `custom`; anything
/// else counts as `hub`); `custom_share` is `hub_share` from the config (default 0.5).
pub fn shown(source: &str, custom_share: Option<f64>, hub: &Side, phone: Option<&Side>) -> Shown {
    let make = |bpm: Option<f64>, quality: &str, source: &str, share: Option<f64>| Shown {
        bpm,
        quality: quality.to_string(),
        source: source.to_string(),
        hub_share: share,
    };
    match source {
        "phone" => match phone {
            Some(p) => make(p.bpm, &p.quality, "phone", Some(0.0)),
            None => make(None, "weak", "phone", Some(0.0)),
        },
        "quality" | "custom" => {
            let h = hub.counts().then_some(hub);
            let p = phone.filter(|p| p.counts());
            match (h, p) {
                (Some(h), Some(p)) => {
                    let share = if source == "quality" {
                        let wh = lin(h.snr_db);
                        let wp = lin(p.snr_db);
                        wh / (wh + wp)
                    } else {
                        custom_share.unwrap_or(0.5).clamp(0.0, 1.0)
                    };
                    let bpm = share * h.bpm.unwrap() + (1.0 - share) * p.bpm.unwrap();
                    make(
                        Some(bpm),
                        worse(&h.quality, &p.quality),
                        source,
                        Some(share),
                    )
                }
                (Some(h), None) => make(h.bpm, &h.quality, source, Some(1.0)),
                (None, Some(p)) => make(p.bpm, &p.quality, source, Some(0.0)),
                (None, None) => make(
                    None,
                    "weak",
                    source,
                    (source == "custom").then(|| custom_share.unwrap_or(0.5).clamp(0.0, 1.0)),
                ),
            }
        }
        _ => make(hub.bpm, &hub.quality, "hub", Some(1.0)),
    }
}

/// Linear SNR, 10^(snr_db/10); a missing SNR counts as 0 dB.
fn lin(snr_db: Option<f64>) -> f64 {
    10f64.powf(snr_db.unwrap_or(0.0) / 10.0)
}

/// Adds `phone` and `shown` to one hr payload (estimate or waiting). The hub side is read from
/// the payload's own `bpm`, `quality` and `snr_db`.
pub fn add_phone_and_shown(
    payload: &mut Value,
    config: &Value,
    phone: Option<&PhoneReading>,
    now_ms: i64,
) {
    let hub = Side {
        bpm: payload["bpm"].as_f64(),
        snr_db: payload["snr_db"].as_f64(),
        quality: payload["quality"].as_str().unwrap_or("weak").to_string(),
    };
    let phone_side = phone.and_then(|p| p.side(now_ms));
    let source = config["kiosk_source"].as_str().unwrap_or("hub");
    let s = shown(
        source,
        config["hub_share"].as_f64(),
        &hub,
        phone_side.as_ref(),
    );
    payload["phone"] = phone.map_or(Value::Null, |p| p.json(now_ms));
    payload["shown"] = s.json();
}

// ------------------------------------------------------------------ camera preview

/// The time the preview ends: `preview_until` of the config, at most 10 minutes after the hub
/// received that config. None when off (null, absent or not a number).
pub fn preview_deadline(config: &Value, config_recv_ms: i64) -> Option<i64> {
    let until = config["preview_until"].as_i64()?;
    Some(until.min(config_recv_ms.saturating_add(PREVIEW_MAX_MS)))
}

pub fn preview_active(config: &Value, config_recv_ms: i64, now_ms: i64) -> bool {
    preview_deadline(config, config_recv_ms).is_some_and(|d| now_ms < d)
}

/// Loopback includes an IPv4 loopback address written as an IPv4-mapped IPv6 address.
pub fn is_loopback(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(a) => a.is_loopback(),
        std::net::IpAddr::V6(a) => {
            a.is_loopback() || a.to_ipv4_mapped().is_some_and(|m| m.is_loopback())
        }
    }
}

/// Section 11: this machine's own pages only when they are signed in (a paired Display or a
/// Management session); on another machine only the one Display Management switched it on for
/// (`kiosk_video`: its token, over TLS); anyone else only while the preview is on.
pub fn may_see_picture(
    peer: std::net::IpAddr,
    signed_in: bool,
    kiosk_video: bool,
    preview_active: bool,
) -> bool {
    (is_loopback(peer) && signed_in) || kiosk_video || preview_active
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;

    fn side(bpm: Option<f64>, snr: Option<f64>) -> Side {
        Side {
            bpm,
            snr_db: snr,
            quality: signal::quality(snr).to_string(),
        }
    }

    #[test]
    fn hub_only_and_phone_only() {
        let h = side(Some(70.0), Some(5.0));
        let p = side(Some(80.0), Some(1.0));
        let s = shown("hub", None, &h, Some(&p));
        assert_eq!(
            (s.bpm, s.quality.as_str(), s.hub_share),
            (Some(70.0), "good", Some(1.0))
        );
        let s = shown("phone", None, &h, Some(&p));
        assert_eq!(
            (s.bpm, s.quality.as_str(), s.hub_share),
            (Some(80.0), "fair", Some(0.0))
        );
        let s = shown("phone", None, &h, None);
        assert_eq!(s.bpm, None);
        // unknown source behaves as hub
        assert_eq!(shown("x", None, &h, None).source, "hub");
    }

    #[test]
    fn quality_weights_by_linear_snr() {
        let h = side(Some(70.0), Some(6.0));
        let p = side(Some(80.0), Some(3.0));
        let s = shown("quality", Some(0.1), &h, Some(&p));
        let (wh, wp) = (10f64.powf(0.6), 10f64.powf(0.3));
        let share = wh / (wh + wp);
        assert!((s.hub_share.unwrap() - share).abs() < 1e-12);
        assert!((s.bpm.unwrap() - (share * 70.0 + (1.0 - share) * 80.0)).abs() < 1e-9);
        assert_eq!(s.quality, "good");
        // equal SNR gives the plain average
        let p2 = side(Some(80.0), Some(6.0));
        assert!((shown("quality", None, &h, Some(&p2)).bpm.unwrap() - 75.0).abs() < 1e-9);
    }

    #[test]
    fn custom_shares_and_default() {
        let h = side(Some(70.0), Some(5.0));
        let p = side(Some(80.0), Some(1.0));
        let s = shown("custom", Some(0.25), &h, Some(&p));
        assert!((s.bpm.unwrap() - 77.5).abs() < 1e-9);
        assert_eq!(s.hub_share, Some(0.25));
        assert_eq!(s.quality, "fair"); // worse of the two
        let s = shown("custom", None, &h, Some(&p));
        assert!((s.bpm.unwrap() - 75.0).abs() < 1e-9);
        assert_eq!(s.hub_share, Some(0.5));
        // out of range shares are clamped
        assert_eq!(shown("custom", Some(7.0), &h, Some(&p)).bpm, Some(70.0));
    }

    #[test]
    fn missing_weak_or_stale_side_is_shown_alone() {
        let good = side(Some(70.0), Some(5.0));
        let weak = side(Some(99.0), Some(-4.0));
        let none = side(None, None);
        for src in ["quality", "custom"] {
            let s = shown(src, Some(0.5), &good, None);
            assert_eq!((s.bpm, s.hub_share), (Some(70.0), Some(1.0)));
            let s = shown(src, Some(0.5), &good, Some(&weak));
            assert_eq!((s.bpm, s.hub_share), (Some(70.0), Some(1.0)));
            let s = shown(src, Some(0.5), &weak, Some(&good));
            assert_eq!((s.bpm, s.hub_share), (Some(70.0), Some(0.0)));
            let s = shown(src, Some(0.5), &none, Some(&good));
            assert_eq!((s.bpm, s.hub_share), (Some(70.0), Some(0.0)));
        }
    }

    #[test]
    fn neither_side_counts() {
        let weak = side(Some(99.0), Some(-4.0));
        let none = side(None, None);
        let s = shown("quality", None, &weak, Some(&weak));
        assert_eq!((s.bpm, s.quality.as_str()), (None, "weak"));
        let s = shown("custom", Some(0.3), &none, None);
        assert_eq!(s.bpm, None);
        assert_eq!(s.hub_share, Some(0.3));
    }

    #[test]
    fn phone_reading_goes_stale_after_3_s() {
        let r = PhoneReading::from_json(
            &json!({"bpm": 71.7, "snr_db": 4.3, "quality": "good"}),
            10_000,
        );
        assert_eq!(
            r.json(10_400),
            json!({"bpm": 71.7, "snr_db": 4.3, "quality": "good", "age_s": 0.4})
        );
        assert!(r.json(13_000).is_object());
        assert!(r.json(13_001).is_null());
        let nobpm = PhoneReading::from_json(&json!({"bpm": null}), 10_000);
        assert!(nobpm.json(10_100).is_null());
    }

    #[test]
    fn payload_gets_phone_and_shown_also_while_waiting() {
        let mut waiting = json!({"t": 1, "bpm": null, "quality": "weak", "snr_db": null});
        add_phone_and_shown(&mut waiting, &json!({}), None, 5);
        assert!(waiting["phone"].is_null());
        assert_eq!(waiting["shown"]["bpm"], Value::Null);
        assert_eq!(waiting["shown"]["source"], "hub");
        let phone = PhoneReading::from_json(&json!({"bpm": 66.0, "snr_db": 4.0}), 1000);
        let cfg = json!({"kiosk_source": "phone"});
        add_phone_and_shown(&mut waiting, &cfg, Some(&phone), 1500);
        assert_eq!(waiting["shown"]["bpm"], 66.0);
        assert_eq!(waiting["phone"]["quality"], "good");
    }

    #[test]
    fn preview_is_clamped_to_ten_minutes() {
        let cfg = json!({"preview_until": 5_000_000});
        assert_eq!(preview_deadline(&cfg, 1_000_000), Some(1_600_000));
        let near = json!({"preview_until": 1_100_000});
        assert_eq!(preview_deadline(&near, 1_000_000), Some(1_100_000));
        assert!(preview_active(&near, 1_000_000, 1_099_999));
        assert!(!preview_active(&near, 1_000_000, 1_100_000));
        assert!(!preview_active(&json!({"preview_until": null}), 1, 2));
        assert!(!preview_active(&json!({}), 1, 2));
        assert!(!preview_active(
            &json!({"preview_until": 5}),
            1_000_000,
            1_000_001
        ));
    }

    #[test]
    fn picture_access_rule() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        for lo in ["127.0.0.1", "127.9.9.9", "::1", "::ffff:127.0.0.1"] {
            assert!(may_see_picture(ip(lo), true, false, false), "{lo}");
            assert!(
                !may_see_picture(ip(lo), false, false, false),
                "{lo} unpaired"
            );
            assert!(
                may_see_picture(ip(lo), false, false, true),
                "{lo} unpaired, preview"
            );
        }
        for other in ["192.168.1.20", "10.0.0.2", "::ffff:192.168.1.20", "fe80::1"] {
            assert!(!may_see_picture(ip(other), false, false, false), "{other}");
            assert!(
                may_see_picture(ip(other), true, true, false),
                "{other} the kiosk with video on"
            );
            assert!(
                !may_see_picture(ip(other), true, false, false),
                "{other} signed in"
            );
            assert!(
                may_see_picture(ip(other), false, false, true),
                "{other} with preview"
            );
        }
    }
}
