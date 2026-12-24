//! The stored hub choice and address parsing.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT_TLS_PORT: u16 = 8443;
pub const DEFAULT_HTTP_PORT: u16 = 8080;
pub const DEFAULT_WSS_PORT: u16 = 9443;

/// The hub the user approved. `fingerprint` is the pin: SHA-256 of the leaf certificate, 64
/// lowercase hex characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubConfig {
    pub name: String,
    /// Host name or address that is tried first (for mDNS hubs: `<host>.local`).
    pub host: String,
    /// Address found by mDNS, tried when the name does not resolve.
    #[serde(default)]
    pub addr: Option<String>,
    pub port: u16,
    pub fingerprint: String,
    #[serde(default = "http_default")]
    pub http_port: u16,
    #[serde(default = "wss_default")]
    pub wss_port: u16,
    /// The highest release of a validly signed build this pinned hub has shown (docs/PROTOCOL.md
    /// section 16): a lower one later is reported as a rollback.
    #[serde(default)]
    pub highest_release: u32,
}

fn http_default() -> u16 {
    DEFAULT_HTTP_PORT
}
fn wss_default() -> u16 {
    DEFAULT_WSS_PORT
}

impl HubConfig {
    pub fn load(dir: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(file(dir)).ok()?;
        let c: Self = serde_json::from_str(&text).ok()?;
        (crate::pin::normalize(&c.fingerprint).as_deref() == Some(c.fingerprint.as_str())
            && valid_host(&c.host))
        .then_some(c)
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(file(dir), serde_json::to_string_pretty(self)?)
    }

    pub fn hub_id(&self) -> String {
        crate::pin::hub_id(&self.fingerprint)
    }
}

pub fn file(dir: &Path) -> PathBuf {
    dir.join("hub.json")
}

/// Letters, digits, dots, hyphens, colons and brackets only: what a host name, an IPv4 address
/// or an IPv6 literal needs. Nothing that could be taken for a URL part or a command argument.
pub fn valid_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
}

/// `host`, `host:port`, `[::1]` or `[::1]:port`; the port defaults to the hub's TLS port.
pub fn parse_address(s: &str) -> Result<(String, u16), String> {
    let s = s.trim();
    let s = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s)
        .trim_end_matches('/');
    let (host, port) = if let Some(rest) = s.strip_prefix('[') {
        let (h, tail) = rest
            .split_once(']')
            .ok_or("an IPv6 address needs a closing ]")?;
        let port = match tail.strip_prefix(':') {
            Some(p) => Some(p),
            None if tail.is_empty() => None,
            None => return Err("text after the ] is not a port".into()),
        };
        (format!("[{h}]"), port)
    } else if s.matches(':').count() > 1 {
        return Err("write an IPv6 address in brackets, like [fe80::1]:8443".into());
    } else {
        match s.split_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (s.to_string(), None),
        }
    };
    if !valid_host(&host) {
        return Err("the address has characters a host name cannot have".into());
    }
    let port = match port {
        None => DEFAULT_TLS_PORT,
        Some(p) => p
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or("the port must be a number from 1 to 65535")?,
    };
    Ok((host, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(
            parse_address("plutoniumhost.local").unwrap(),
            ("plutoniumhost.local".into(), 8443)
        );
        assert_eq!(
            parse_address(" 192.168.88.253:9443 ").unwrap(),
            ("192.168.88.253".into(), 9443)
        );
        assert_eq!(
            parse_address("https://hub.local:8443/").unwrap(),
            ("hub.local".into(), 8443)
        );
        assert_eq!(
            parse_address("[fe80::1]").unwrap(),
            ("[fe80::1]".into(), 8443)
        );
        assert_eq!(parse_address("[::1]:1234").unwrap(), ("[::1]".into(), 1234));
        for bad in [
            "", "a:b", "a:0", "a:70000", "fe80::1", "a b", "a;b", "[::1", "[::1]x", "a/b",
        ] {
            assert!(parse_address(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn config_round_trip_and_validation() {
        let dir = std::env::temp_dir().join(format!("rppg-mgmt-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(HubConfig::load(&dir).is_none());
        let c = HubConfig {
            name: "plutoniumhost".into(),
            host: "plutoniumhost.local".into(),
            addr: Some("192.168.88.253".into()),
            port: 8443,
            fingerprint: "f7ed46fc".repeat(8),
            http_port: 8080,
            wss_port: 9443,
            highest_release: 0,
        };
        c.save(&dir).unwrap();
        assert_eq!(HubConfig::load(&dir), Some(c.clone()));
        assert_eq!(c.hub_id(), "f7ed46fc");
        // a hand-edited file with a bad fingerprint is not trusted
        let bad = HubConfig {
            fingerprint: "xyz".into(),
            ..c
        };
        bad.save(&dir).unwrap();
        assert!(HubConfig::load(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
