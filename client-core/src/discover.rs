//! Finding hubs by mDNS (`_rppg._tcp.local.`, docs/PROTOCOL.md 15.3). The records are not
//! authenticated: this only lists candidates, the pinned fingerprint decides.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::Serialize;

use crate::config::{DEFAULT_HTTP_PORT, DEFAULT_WSS_PORT};

pub const SERVICE: &str = "_rppg._tcp.local.";

/// The TXT records of 15.3.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Txt {
    pub id: String,
    pub http: u16,
    pub wss: u16,
    pub pairing: bool,
}

/// None unless `v=1` and `id` is 8 lowercase hex characters. A missing `http` or `wss` (a hub from
/// before the key existed) gets the default port.
pub fn parse_txt(prop: impl Fn(&str) -> Option<String>) -> Option<Txt> {
    if prop("v").as_deref() != Some("1") {
        return None;
    }
    let id = prop("id").filter(|i| {
        i.len() == 8
            && i.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })?;
    let port = |k: &str, d: u16| match prop(k) {
        None => Some(d),
        Some(p) => p.parse::<u16>().ok().filter(|p| *p != 0),
    };
    Some(Txt {
        id,
        http: port("http", DEFAULT_HTTP_PORT)?,
        wss: port("wss", DEFAULT_WSS_PORT)?,
        pairing: prop("pair").as_deref() == Some("1"),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SeenHub {
    pub name: String,
    /// `<host>.local` without the final dot.
    pub host: String,
    pub addr: Option<String>,
    pub port: u16,
    pub id: String,
    pub http: u16,
    pub wss: u16,
    pub pairing: bool,
}

fn instance_of(fullname: &str) -> String {
    fullname
        .strip_suffix(SERVICE)
        .map_or(fullname, |s| s.trim_end_matches('.'))
        .to_string()
}

fn usable(a: &Ipv4Addr) -> bool {
    let o = a.octets();
    !a.is_loopback()
        && !a.is_link_local()
        && !a.is_unspecified()
        && !(o[0] == 100 && (64..128).contains(&o[1]))
}

/// Private addresses first, never loopback, link-local or Tailscale (100.64/10).
pub fn best_addr(addrs: &[Ipv4Addr]) -> Option<Ipv4Addr> {
    addrs
        .iter()
        .copied()
        .filter(usable)
        .min_by_key(|a| !a.is_private())
}

pub fn seen_from(
    fullname: &str,
    hostname: &str,
    port: u16,
    addrs: &[Ipv4Addr],
    prop: impl Fn(&str) -> Option<String>,
) -> Option<SeenHub> {
    let txt = parse_txt(prop)?;
    let addr = best_addr(addrs);
    let host = hostname.trim_end_matches('.').to_string();
    if host.is_empty() && addr.is_none() {
        return None;
    }
    Some(SeenHub {
        name: instance_of(fullname),
        host: if host.is_empty() {
            addr?.to_string()
        } else {
            host
        },
        addr: addr.map(|a| a.to_string()),
        port,
        id: txt.id,
        http: txt.http,
        wss: txt.wss,
        pairing: txt.pairing,
    })
}

/// Browses for `wait` and returns what answered, one entry per hub id and name.
pub async fn browse(wait: Duration) -> Result<Vec<SeenHub>, String> {
    tokio::task::spawn_blocking(move || {
        let d = ServiceDaemon::new().map_err(|e| format!("mDNS: {e}"))?;
        let rx = d.browse(SERVICE).map_err(|e| format!("mDNS: {e}"))?;
        let end = Instant::now() + wait;
        let mut found: Vec<SeenHub> = Vec::new();
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(ServiceEvent::ServiceResolved(r)) => {
                    let addrs: Vec<Ipv4Addr> = r.get_addresses_v4().into_iter().collect();
                    let prop = |k: &str| r.get_property_val_str(k).map(str::to_string);
                    if let Some(h) = seen_from(
                        r.get_fullname(),
                        r.get_hostname(),
                        r.get_port(),
                        &addrs,
                        prop,
                    ) && !found.iter().any(|f| f.id == h.id && f.name == h.name)
                    {
                        found.push(h);
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        let _ = d.shutdown();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(found)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn txt(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k: &str| m.get(k).cloned()
    }

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    #[test]
    fn txt_records() {
        let t = parse_txt(txt(&[
            ("v", "1"),
            ("id", "f7ed46fc"),
            ("http", "8080"),
            ("mqtt", "1883"),
            ("mqtts", "8883"),
            ("wss", "9443"),
            ("pair", "1"),
        ]))
        .unwrap();
        assert_eq!(
            t,
            Txt {
                id: "f7ed46fc".into(),
                http: 8080,
                wss: 9443,
                pairing: true
            }
        );
        // an older hub without http and wss: defaults
        let t = parse_txt(txt(&[("v", "1"), ("id", "f7ed46fc"), ("pair", "0")])).unwrap();
        assert_eq!((t.http, t.wss, t.pairing), (8080, 9443, false));
        // refused: another version, no or bad id, bad port
        assert!(parse_txt(txt(&[("v", "2"), ("id", "f7ed46fc")])).is_none());
        assert!(parse_txt(txt(&[("id", "f7ed46fc")])).is_none());
        assert!(parse_txt(txt(&[("v", "1"), ("id", "F7ED46FC")])).is_none());
        assert!(parse_txt(txt(&[("v", "1"), ("id", "f7ed46f")])).is_none());
        assert!(parse_txt(txt(&[("v", "1"), ("id", "f7ed46fc"), ("wss", "x")])).is_none());
        assert!(parse_txt(txt(&[("v", "1"), ("id", "f7ed46fc"), ("http", "0")])).is_none());
    }

    #[test]
    fn a_resolved_service_becomes_a_candidate() {
        let h = seen_from(
            "plutoniumhost._rppg._tcp.local.",
            "plutoniumhost.local.",
            8443,
            &[ip("100.101.1.1"), ip("169.254.1.1"), ip("192.168.88.253")],
            txt(&[("v", "1"), ("id", "f7ed46fc"), ("pair", "0")]),
        )
        .unwrap();
        assert_eq!(h.name, "plutoniumhost");
        assert_eq!(h.host, "plutoniumhost.local");
        assert_eq!(h.addr.as_deref(), Some("192.168.88.253"));
        assert_eq!((h.port, h.id.as_str()), (8443, "f7ed46fc"));
        // no usable address but a host name: still a candidate
        let h = seen_from(
            "x._rppg._tcp.local.",
            "x.local.",
            8443,
            &[],
            txt(&[("v", "1"), ("id", "00000000")]),
        )
        .unwrap();
        assert_eq!((h.host.as_str(), h.addr), ("x.local", None));
        // neither: dropped; bad TXT: dropped
        assert!(
            seen_from(
                "x._rppg._tcp.local.",
                "",
                8443,
                &[],
                txt(&[("v", "1"), ("id", "00000000")])
            )
            .is_none()
        );
        assert!(
            seen_from(
                "x._rppg._tcp.local.",
                "x.local.",
                8443,
                &[ip("10.0.0.1")],
                txt(&[])
            )
            .is_none()
        );
    }
}
