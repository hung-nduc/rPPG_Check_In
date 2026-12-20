//! mDNS announcement `_rppg._tcp.local.` (docs/PROTOCOL.md section 15.3). It only helps phones
//! find candidates; the pinned certificate fingerprint decides who is the hub.

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use mdns_sd::{RecvTimeoutError, ServiceDaemon, ServiceEvent, ServiceInfo};

use crate::{App, Level, now_ns};

pub const SERVICE: &str = "_rppg._tcp.local.";

#[derive(Debug, Clone)]
pub struct Announce {
    pub name: String,
    pub hub_id: String,
    pub host: String,
    pub port: u16,
    pub http: u16,
    pub mqtt: u16,
    pub mqtts: u16,
    /// MQTT over WebSocket over TLS (the Management app's pinned connection).
    pub wss: u16,
}

/// The TXT records.
pub fn txt(a: &Announce, pairing: bool) -> Vec<(String, String)> {
    vec![
        ("v".into(), "1".into()),
        ("id".into(), a.hub_id.clone()),
        ("http".into(), a.http.to_string()),
        ("mqtt".into(), a.mqtt.to_string()),
        ("mqtts".into(), a.mqtts.to_string()),
        ("wss".into(), a.wss.to_string()),
        ("pair".into(), if pairing { "1" } else { "0" }.into()),
    ]
}

fn dns_label(host: &str) -> String {
    let s: String = host
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if s.is_empty() { "rppg-hub".into() } else { s }
}

fn info(a: &Announce, pairing: bool) -> Result<ServiceInfo, mdns_sd::Error> {
    Ok(ServiceInfo::new(
        SERVICE,
        &a.name,
        &format!("{}.local.", dns_label(&a.host)),
        "",
        a.port,
        txt(a, pairing).as_slice(),
    )?
    .enable_addr_auto())
}

/// A hub found by browsing `_rppg._tcp.local.` (its own announcement included).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SeenHub {
    #[serde(skip)]
    pub fullname: String,
    /// The instance name.
    pub name: String,
    /// The 8-character hub id from the TXT record (the start of the certificate fingerprint).
    pub hub_id: String,
    pub address: String,
    /// The TLS port (the announced service port) and the plain HTTP port.
    pub port: u16,
    pub http: Option<u16>,
    /// `pair=1`: pairing is open on that hub.
    pub pairing: bool,
}

/// The instance name of a full service name (`plutonium._rppg._tcp.local.`).
fn instance_of(fullname: &str) -> String {
    fullname
        .strip_suffix(SERVICE)
        .map_or(fullname, |s| s.trim_end_matches('.'))
        .to_string()
}

/// What one resolved service says about a hub; None when it has no usable id or address. The
/// TXT records are not authenticated: this only lists candidates.
pub fn seen_from(
    fullname: &str,
    port: u16,
    addrs: &[Ipv4Addr],
    prop: impl Fn(&str) -> Option<String>,
) -> Option<SeenHub> {
    let hub_id = prop("id").filter(|i| i.len() == 8 && i.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let address = crate::tls::choose_lan_ipv4(addrs, None).or_else(|| addrs.first().copied())?;
    Some(SeenHub {
        fullname: fullname.to_string(),
        name: instance_of(fullname),
        hub_id,
        address: address.to_string(),
        port,
        http: prop("http").and_then(|p| p.parse().ok()),
        pairing: prop("pair").as_deref() == Some("1"),
    })
}

/// The hubs the browser has seen, cached for `GET /api/display/hubs`.
#[derive(Default)]
pub struct SeenHubs {
    list: Mutex<Vec<SeenHub>>,
    rescan: AtomicBool,
}

impl SeenHubs {
    pub fn upsert(&self, h: SeenHub) {
        let mut l = self.list.lock().unwrap();
        match l.iter_mut().find(|x| x.fullname == h.fullname) {
            Some(x) => *x = h,
            None => l.push(h),
        }
    }

    pub fn remove(&self, fullname: &str) {
        self.list.lock().unwrap().retain(|x| x.fullname != fullname);
    }

    pub fn clear(&self) {
        self.list.lock().unwrap().clear();
    }

    pub fn list(&self) -> Vec<SeenHub> {
        self.list.lock().unwrap().clone()
    }

    /// Asks the browser thread to forget the cache and ask the network again.
    pub fn request_rescan(&self) {
        self.rescan.store(true, Ordering::SeqCst);
    }

    fn take_rescan(&self) -> bool {
        self.rescan.swap(false, Ordering::SeqCst)
    }
}

/// Browses `_rppg._tcp.local.` on a thread of its own and keeps `app.hubs` current. The daemon
/// re-queries the network by itself; a rescan clears the cache and starts the browse again.
fn spawn_browser(app: Arc<App>, daemon: ServiceDaemon) {
    let Ok(mut rx) = daemon.browse(SERVICE) else {
        app.log(Level::Warn, "mDNS: could not browse for other hubs");
        return;
    };
    std::thread::spawn(move || {
        loop {
            if app.hubs.take_rescan() {
                let _ = daemon.stop_browse(SERVICE);
                app.hubs.clear();
                match daemon.browse(SERVICE) {
                    Ok(r) => rx = r,
                    Err(_) => return,
                }
            }
            match rx.recv_timeout(std::time::Duration::from_millis(500)) {
                Ok(ServiceEvent::ServiceResolved(r)) => {
                    let addrs: Vec<Ipv4Addr> = r.get_addresses_v4().into_iter().collect();
                    let prop = |k: &str| r.get_property_val_str(k).map(str::to_string);
                    if let Some(h) = seen_from(r.get_fullname(), r.get_port(), &addrs, prop) {
                        app.hubs.upsert(h);
                    }
                }
                Ok(ServiceEvent::ServiceRemoved(_, full)) => app.hubs.remove(&full),
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}

/// Keeps the announcement running; dropping or `stop` withdraws it.
pub struct Discovery {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Discovery {
    pub fn stop(&self) {
        if let Ok(rx) = self.daemon.unregister(&self.fullname) {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(1));
        }
        if let Ok(rx) = self.daemon.shutdown() {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(1));
        }
    }
}

/// Announces the hub and re-announces when pairing opens or closes.
pub fn start(app: Arc<App>, a: Announce) -> Result<Arc<Discovery>, mdns_sd::Error> {
    let daemon = ServiceDaemon::new()?;
    let first = info(&a, false)?;
    let fullname = first.get_fullname().to_string();
    daemon.register(first)?;
    app.log(
        Level::Info,
        format!("mDNS: announcing {fullname} on port {}", a.port),
    );
    let d = Arc::new(Discovery {
        daemon: daemon.clone(),
        fullname,
    });
    spawn_browser(app.clone(), daemon.clone());
    tokio::spawn(async move {
        let mut last = false;
        let mut tick = tokio::time::interval(std::time::Duration::from_millis(500));
        loop {
            tick.tick().await;
            let open = app.sec.pairing_open(now_ns() / 1_000_000);
            if open != last {
                last = open;
                match info(&a, open) {
                    Ok(i) => {
                        if let Err(e) = daemon.register(i) {
                            app.log(Level::Warn, format!("mDNS update failed: {e}"));
                        }
                    }
                    Err(e) => app.log(Level::Warn, format!("mDNS update failed: {e}")),
                }
            }
        }
    });
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Announce {
        Announce {
            name: "plutoniumhost".into(),
            hub_id: "3fa2c1d0".into(),
            host: "plutonium host".into(),
            port: 8443,
            http: 8080,
            mqtt: 1883,
            mqtts: 8883,
            wss: 9443,
        }
    }

    #[test]
    fn txt_records_follow_the_protocol() {
        let t = txt(&sample(), false);
        let get = |k: &str| t.iter().find(|(a, _)| a == k).unwrap().1.clone();
        assert_eq!(get("v"), "1");
        assert_eq!(get("id"), "3fa2c1d0");
        assert_eq!(get("http"), "8080");
        assert_eq!(get("mqtt"), "1883");
        assert_eq!(get("mqtts"), "8883");
        assert_eq!(get("wss"), "9443");
        assert_eq!(get("pair"), "0");
        let t = txt(&sample(), true);
        assert!(t.contains(&("pair".into(), "1".into())));
    }

    #[test]
    fn a_resolved_service_becomes_a_seen_hub() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        let txt = |k: &str| match k {
            "id" => Some("3fa2c1d0".to_string()),
            "http" => Some("8080".to_string()),
            "pair" => Some("1".to_string()),
            _ => None,
        };
        let h = seen_from(
            "plutoniumhost._rppg._tcp.local.",
            8443,
            &[ip("100.101.1.1"), ip("192.168.88.10")],
            txt,
        )
        .unwrap();
        assert_eq!(h.name, "plutoniumhost");
        assert_eq!(h.hub_id, "3fa2c1d0");
        assert_eq!(
            h.address, "192.168.88.10",
            "the LAN address, not Tailscale's"
        );
        assert_eq!((h.port, h.http, h.pairing), (8443, Some(8080), true));
        // no id, a bad id or no address: not listed
        assert!(seen_from("x._rppg._tcp.local.", 1, &[ip("10.0.0.1")], |_| None).is_none());
        let bad = |k: &str| (k == "id").then(|| "zz".to_string());
        assert!(seen_from("x._rppg._tcp.local.", 1, &[ip("10.0.0.1")], bad).is_none());
        assert!(seen_from("x._rppg._tcp.local.", 1, &[], txt).is_none());
    }

    #[test]
    fn the_cache_updates_removes_and_clears() {
        let c = SeenHubs::default();
        let mk = |n: &str, pairing| SeenHub {
            fullname: format!("{n}._rppg._tcp.local."),
            name: n.into(),
            hub_id: "3fa2c1d0".into(),
            address: "10.0.0.2".into(),
            port: 8443,
            http: None,
            pairing,
        };
        c.upsert(mk("a", false));
        c.upsert(mk("b", false));
        c.upsert(mk("a", true));
        let l = c.list();
        assert_eq!(l.len(), 2);
        assert!(l.iter().find(|h| h.name == "a").unwrap().pairing);
        c.remove("b._rppg._tcp.local.");
        assert_eq!(c.list().len(), 1);
        assert!(!c.take_rescan());
        c.request_rescan();
        assert!(c.take_rescan() && !c.take_rescan());
        c.clear();
        assert!(c.list().is_empty());
    }

    #[test]
    fn host_label_is_dns_safe() {
        assert_eq!(dns_label("plutonium host_1"), "plutonium-host-1");
        assert!(info(&sample(), true).is_ok());
    }
}

#[cfg(test)]
mod network_tests {
    use super::*;
    use mdns_sd::ServiceEvent;

    /// Needs working multicast on this machine: `cargo test -- --ignored mdns`.
    #[tokio::test]
    #[ignore = "needs multicast on the network interface"]
    async fn mdns_announces_and_flips_the_pair_flag() {
        let app = App::new(8);
        let a = Announce {
            name: format!("rppg-test-{}", std::process::id()),
            hub_id: "3fa2c1d0".into(),
            host: "rppg-test-host".into(),
            port: 8443,
            http: 8080,
            mqtt: 1883,
            mqtts: 8883,
            wss: 9443,
        };
        let d = start(app.clone(), a.clone()).unwrap();
        let browser = ServiceDaemon::new().unwrap();
        let rx = browser.browse(SERVICE).unwrap();
        let pair_flag = |ev: ServiceEvent| match ev {
            ServiceEvent::ServiceResolved(r) if r.get_fullname().starts_with(&a.name) => {
                assert_eq!(r.get_port(), 8443);
                assert_eq!(r.get_property_val_str("id"), Some("3fa2c1d0"));
                r.get_property_val_str("pair").map(str::to_string)
            }
            _ => None,
        };
        let wait = |want: &'static str| {
            let rx = rx.clone();
            async move {
                let end = std::time::Instant::now() + Duration::from_secs(15);
                while std::time::Instant::now() < end {
                    if let Ok(ev) = rx.try_recv()
                        && pair_flag(ev).as_deref() == Some(want)
                    {
                        return true;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                false
            }
        };
        use std::time::Duration;
        assert!(wait("0").await, "found with pair=0");
        app.sec
            .pairing
            .lock()
            .unwrap()
            .open(now_ns() / 1_000_000, "123456".into());
        assert!(wait("1").await, "pair=1 while open");
        d.stop();
    }
}
