//! Keeping the stored hub address current. The proxy always dials the stored address (no lookup
//! per request). A background task browses mDNS now and then, and a failed connection triggers
//! one more lookup (debounced); when the hub with the pinned id has moved, the stored address and
//! ports are replaced and handed to the app to persist.
//!
//! Trust: the mDNS answer is not authenticated, and it is only used when its TXT `id` equals the
//! pinned hub id. Even then it is only an address to dial: the certificate pin is enforced on
//! every connection, so a spoofed answer can at worst make a connection fail (a denial of
//! service), never send anything to another device.

use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::config::HubConfig;
use crate::discover::{self, SeenHub};

/// How often the background task browses.
pub const EVERY: Duration = Duration::from_secs(60);
/// How long one browse listens.
pub const BROWSE_FOR: Duration = Duration::from_secs(3);
/// Lookups triggered by failures are at least this far apart.
pub const MIN_GAP: Duration = Duration::from_secs(5);

type LookupFuture = Pin<Box<dyn Future<Output = Vec<SeenHub>> + Send>>;

/// Finds the hubs on the network (for the hub given). The default browses mDNS; tests put a fake.
#[derive(Clone)]
pub struct Lookup(pub Arc<dyn Fn(&HubConfig) -> LookupFuture + Send + Sync>);

impl std::fmt::Debug for Lookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Lookup")
    }
}

impl Lookup {
    pub fn new<F, Fut>(f: F) -> Self
    where
        F: Fn(&HubConfig) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Vec<SeenHub>> + Send + 'static,
    {
        Self(Arc::new(move |h| Box::pin(f(h))))
    }

    /// mDNS, one short browse; nothing for a hub on this machine (loopback).
    pub fn mdns() -> Self {
        Self::new(|hub| {
            let skip = is_loopback(hub);
            async move {
                if skip {
                    return Vec::new();
                }
                discover::browse(BROWSE_FOR).await.unwrap_or_default()
            }
        })
    }
}

/// Called with the new hub choice after the address changed, to write it to the app's file.
#[derive(Clone)]
pub struct OnUpdate(pub Arc<dyn Fn(&HubConfig) + Send + Sync>);

impl std::fmt::Debug for OnUpdate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OnUpdate")
    }
}

impl OnUpdate {
    pub fn new(f: impl Fn(&HubConfig) + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
}

/// Is the hub on this machine (the Display app's "this machine" choice)?
pub fn is_loopback(hub: &HubConfig) -> bool {
    let is = |h: &str| {
        let h = h.trim_matches(['[', ']']);
        h.eq_ignore_ascii_case("localhost") || h.parse::<IpAddr>().is_ok_and(|a| a.is_loopback())
    };
    is(&hub.host) || hub.addr.as_deref().is_some_and(is)
}

/// The hub config with the address and ports of the service whose id is the pinned one, or None
/// when it is not among `seen` or nothing changed. Only the address and the ports are taken; the
/// name, host name and fingerprint stay. A service without an IPv4 address keeps the stored one.
pub fn updated(hub: &HubConfig, seen: &[SeenHub]) -> Option<HubConfig> {
    let id = hub.hub_id();
    let mut same = seen.iter().filter(|s| s.id == id);
    let first = same.next()?;
    // several instances with the id (a hub on two names): stay on the one already used
    let s = std::iter::once(first)
        .chain(same)
        .find(|s| s.addr.is_some() && s.addr == hub.addr)
        .unwrap_or(first);
    let new = HubConfig {
        addr: s.addr.clone().or_else(|| hub.addr.clone()),
        port: s.port,
        http_port: s.http,
        wss_port: s.wss,
        ..hub.clone()
    };
    (new != *hub).then_some(new)
}

/// At most one `allow` per `gap`.
#[derive(Debug)]
pub struct Debounce {
    gap: Duration,
    last: Option<Instant>,
}

impl Debounce {
    pub fn new(gap: Duration) -> Self {
        Self { gap, last: None }
    }

    pub fn allow(&mut self, now: Instant) -> bool {
        if self.last.is_some_and(|l| now.duration_since(l) < self.gap) {
            return false;
        }
        self.last = Some(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub() -> HubConfig {
        HubConfig {
            name: "plutoniumhost".into(),
            host: "plutoniumhost.local".into(),
            addr: Some("192.168.88.253".into()),
            port: 8443,
            fingerprint: "f7ed46fc".repeat(8),
            http_port: 8080,
            wss_port: 9443,
            highest_release: 0,
        }
    }

    fn seen(id: &str, addr: Option<&str>, port: u16, http: u16, wss: u16) -> SeenHub {
        SeenHub {
            name: "x".into(),
            host: "plutoniumhost.local".into(),
            addr: addr.map(str::to_string),
            port,
            id: id.into(),
            http,
            wss,
            pairing: false,
        }
    }

    #[test]
    fn the_pinned_id_moves_the_address() {
        let h = hub();
        let n = updated(
            &h,
            &[seen("f7ed46fc", Some("192.168.88.10"), 8443, 8080, 9443)],
        )
        .unwrap();
        assert_eq!(n.addr.as_deref(), Some("192.168.88.10"));
        assert_eq!(
            (n.name.as_str(), n.host.as_str()),
            ("plutoniumhost", "plutoniumhost.local")
        );
        assert_eq!(n.fingerprint, h.fingerprint);
        // unchanged: nothing to do
        assert!(
            updated(
                &h,
                &[seen("f7ed46fc", Some("192.168.88.253"), 8443, 8080, 9443)]
            )
            .is_none()
        );
        // no service at all
        assert!(updated(&h, &[]).is_none());
    }

    #[test]
    fn port_changes_are_detected() {
        let h = hub();
        for s in [
            seen("f7ed46fc", Some("192.168.88.253"), 8444, 8080, 9443),
            seen("f7ed46fc", Some("192.168.88.253"), 8443, 8081, 9443),
            seen("f7ed46fc", Some("192.168.88.253"), 8443, 8080, 9444),
        ] {
            let n = updated(&h, &[s]).unwrap();
            assert_eq!(n.addr, h.addr);
            assert_ne!((n.port, n.http_port, n.wss_port), (8443, 8080, 9443));
        }
    }

    #[test]
    fn other_ids_are_ignored() {
        let h = hub();
        let other = seen("00000000", Some("10.0.0.9"), 1, 2, 3);
        assert!(updated(&h, std::slice::from_ref(&other)).is_none());
        // the right one among others wins
        let right = seen("f7ed46fc", Some("192.168.88.7"), 8443, 8080, 9443);
        let n = updated(&h, &[other, right]).unwrap();
        assert_eq!(n.addr.as_deref(), Some("192.168.88.7"));
    }

    #[test]
    fn a_service_without_ipv4_keeps_the_stored_address_and_the_current_instance_wins() {
        let h = hub();
        let n = updated(&h, &[seen("f7ed46fc", None, 9000, 8080, 9443)]).unwrap();
        assert_eq!((n.addr, n.port), (h.addr.clone(), 9000));
        // two instances: the one on the stored address is kept, so nothing changes
        let two = [
            seen("f7ed46fc", Some("192.168.88.99"), 8443, 8080, 9443),
            seen("f7ed46fc", Some("192.168.88.253"), 8443, 8080, 9443),
        ];
        assert!(updated(&h, &two).is_none());
    }

    #[test]
    fn debounce_allows_one_per_gap() {
        let t = Instant::now();
        let mut d = Debounce::new(Duration::from_secs(5));
        assert!(d.allow(t));
        assert!(!d.allow(t + Duration::from_secs(1)));
        assert!(!d.allow(t + Duration::from_millis(4999)));
        assert!(d.allow(t + Duration::from_secs(5)));
        assert!(!d.allow(t + Duration::from_secs(6)));
    }

    #[test]
    fn loopback_hubs_are_recognised() {
        let mut h = hub();
        assert!(!is_loopback(&h));
        h.host = "127.0.0.1".into();
        assert!(is_loopback(&h));
        h.host = "[::1]".into();
        assert!(is_loopback(&h));
        h.host = "localhost".into();
        assert!(is_loopback(&h));
    }
}
