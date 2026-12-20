//! mDNS announcement `_rppg._tcp.local.` (docs/PROTOCOL.md section 15.3). It only helps phones
//! find candidates; the pinned certificate fingerprint decides who is the hub.

use std::sync::Arc;

use mdns_sd::{ServiceDaemon, ServiceInfo};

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
}

/// The TXT records.
pub fn txt(a: &Announce, pairing: bool) -> Vec<(String, String)> {
    vec![
        ("v".into(), "1".into()),
        ("id".into(), a.hub_id.clone()),
        ("http".into(), a.http.to_string()),
        ("mqtt".into(), a.mqtt.to_string()),
        ("mqtts".into(), a.mqtts.to_string()),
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
        assert_eq!(get("pair"), "0");
        let t = txt(&sample(), true);
        assert!(t.contains(&("pair".into(), "1".into())));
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
