//! The hub's own identity: a P-256 key and a self-signed certificate made on the first start
//! (docs/PROTOCOL.md section 15.1). Phones pin the certificate's SHA-256 fingerprint.

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};

/// The broker's MQTT-over-WebSocket-over-TLS port (Mosquitto, same certificate as the hub).
pub const BROKER_WSS_PORT: u16 = 9443;

/// Key pair and certificate of this hub.
pub struct Identity {
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
    /// SHA-256 of the certificate DER, 64 lowercase hex characters.
    pub fingerprint: String,
}

/// Lowercase hex SHA-256 of a certificate's DER bytes.
pub fn fingerprint_of(cert_der: &[u8]) -> String {
    hex(&Sha256::digest(cert_der))
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Hub id: the first 8 characters of the fingerprint.
pub fn hub_id(fingerprint: &str) -> String {
    fingerprint.chars().take(8).collect()
}

/// `3fa2 c1d0`, for the eye.
pub fn short_fp(fingerprint: &str) -> String {
    let id = hub_id(fingerprint);
    format!("{} {}", &id[..id.len().min(4)], id.get(4..).unwrap_or(""))
}

/// The ring provider (the classic suites; the post-quantum key exchange of newer rustls is not
/// needed for a P-256 certificate on a private network).
#[allow(deprecated)]
pub fn ring_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

impl Identity {
    pub fn hub_id(&self) -> String {
        hub_id(&self.fingerprint)
    }

    /// Reads `<dir>/hub.key` and `hub.crt`, or makes them (names: host, `<host>.local`,
    /// localhost, 127.0.0.1 and the IPv4 addresses of this machine now).
    pub fn load_or_create(dir: &Path, host: &str) -> Result<Self> {
        let key_path = dir.join("hub.key");
        let crt_path = dir.join("hub.crt");
        if key_path.exists() && crt_path.exists() {
            return Self::load(&key_path, &crt_path);
        }
        std::fs::create_dir_all(dir)?;
        let mut names = vec![
            host.to_string(),
            format!("{host}.local"),
            "localhost".into(),
            "127.0.0.1".into(),
        ];
        names.extend(lan_candidates().iter().map(|a| a.to_string()));
        names.sort();
        names.dedup();
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
        let mut params = rcgen::CertificateParams::new(names)?;
        let year = 1970 + (crate::now_ns() / 1_000_000_000 / 31_556_952) as i32;
        params.not_before = rcgen::date_time_ymd(2020, 1, 1);
        params.not_after = rcgen::date_time_ymd(year + 10, 12, 31);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, format!("rppg hub {host}"));
        let cert = params.self_signed(&key)?;
        write_private(&key_path, key.serialize_pem().as_bytes())?;
        std::fs::write(&crt_path, cert.pem())?;
        Self::load(&key_path, &crt_path)
    }

    fn load(key_path: &Path, crt_path: &Path) -> Result<Self> {
        let cert = CertificateDer::from_pem_file(crt_path)
            .with_context(|| format!("reading {}", crt_path.display()))?;
        let key = PrivateKeyDer::from_pem_file(key_path)
            .with_context(|| format!("reading {}", key_path.display()))?;
        Ok(Self {
            fingerprint: fingerprint_of(&cert),
            cert_der: cert.to_vec(),
            key_der: key.secret_der().to_vec(),
        })
    }

    /// Server side TLS settings: HTTP/1.1 only (WebSocket upgrades), no client certificates.
    pub fn server_config(&self) -> Result<rustls::ServerConfig> {
        let mut cfg = rustls::ServerConfig::builder_with_provider(Arc::new(ring_provider()))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(self.cert_der.clone())],
                PrivateKeyDer::try_from(self.key_der.clone())
                    .map_err(|e| anyhow::anyhow!("{e}"))?,
            )?;
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(cfg)
    }
}

/// Writes a secret file, readable by the owner only where the system has file modes.
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(data)
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, data)
    }
}

/// IPv4 addresses of this machine's interfaces (without loopback).
pub fn lan_candidates() -> Vec<Ipv4Addr> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(a) if !a.is_loopback() => Some(a),
            _ => None,
        })
        .collect()
}

fn is_private(a: Ipv4Addr) -> bool {
    a.is_private() // 10/8, 172.16/12, 192.168/16
}

/// 100.64.0.0/10 (carrier-grade NAT, which is where Tailscale lives).
fn is_cgnat(a: Ipv4Addr) -> bool {
    let o = a.octets();
    o[0] == 100 && (64..128).contains(&o[1])
}

/// The address the QR code gives to phones: private ranges first, never Tailscale or
/// link-local; with several, the one the default route uses, else the first.
pub fn choose_lan_ipv4(
    candidates: &[Ipv4Addr],
    default_route: Option<Ipv4Addr>,
) -> Option<Ipv4Addr> {
    let usable: Vec<Ipv4Addr> = candidates
        .iter()
        .copied()
        .filter(|a| !a.is_loopback() && !a.is_link_local() && !is_cgnat(*a) && !a.is_unspecified())
        .collect();
    let private: Vec<Ipv4Addr> = usable.iter().copied().filter(|a| is_private(*a)).collect();
    let pool = if private.is_empty() { usable } else { private };
    default_route
        .filter(|d| pool.contains(d))
        .or_else(|| pool.first().copied())
}

/// The local address a packet to the internet would leave from (nothing is sent).
fn default_route_ip() -> Option<Ipv4Addr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("8.8.8.8:80").ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(a) => Some(a),
        _ => None,
    }
}

pub fn lan_ipv4() -> Option<Ipv4Addr> {
    choose_lan_ipv4(&lan_candidates(), default_route_ip())
}

pub fn host_name() -> String {
    hostname::get()
        .ok()
        .and_then(|h| h.into_string().ok())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "rppg-hub".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    #[test]
    fn fingerprint_is_sha256_hex() {
        // SHA-256 of the empty string
        assert_eq!(
            fingerprint_of(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(hub_id(&fingerprint_of(b"")), "e3b0c442");
        assert_eq!(short_fp(&fingerprint_of(b"")), "e3b0 c442");
    }

    #[test]
    fn identity_is_created_once_and_reloaded() {
        let dir = std::env::temp_dir().join(format!("rppg-tls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = Identity::load_or_create(&dir, "testhost").unwrap();
        assert_eq!(a.fingerprint.len(), 64);
        assert!(
            a.fingerprint
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_uppercase())
        );
        let b = Identity::load_or_create(&dir, "other").unwrap();
        assert_eq!(a.fingerprint, b.fingerprint);
        assert!(a.server_config().is_ok());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(dir.join("hub.key"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(m & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
        let c = Identity::load_or_create(&dir, "testhost").unwrap();
        assert_ne!(a.fingerprint, c.fingerprint);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lan_address_choice() {
        // Tailscale and link-local never; private first
        assert_eq!(
            choose_lan_ipv4(&[ip("100.101.1.1"), ip("192.168.88.10")], None),
            Some(ip("192.168.88.10"))
        );
        assert_eq!(
            choose_lan_ipv4(&[ip("100.101.1.1"), ip("169.254.3.4")], None),
            None
        );
        // with several private ones, the default route wins
        let both = [ip("10.0.0.5"), ip("192.168.88.10")];
        assert_eq!(
            choose_lan_ipv4(&both, Some(ip("192.168.88.10"))),
            Some(ip("192.168.88.10"))
        );
        assert_eq!(choose_lan_ipv4(&both, None), Some(ip("10.0.0.5")));
        // a default route through Tailscale is ignored
        assert_eq!(
            choose_lan_ipv4(&both, Some(ip("100.101.1.1"))),
            Some(ip("10.0.0.5"))
        );
        // 172.16-31 is private, 172.32 is not
        assert_eq!(
            choose_lan_ipv4(&[ip("172.32.0.1"), ip("172.20.0.1")], None),
            Some(ip("172.20.0.1"))
        );
        // no private address: fall back to a public one
        assert_eq!(choose_lan_ipv4(&[ip("8.8.4.4")], None), Some(ip("8.8.4.4")));
    }
}
