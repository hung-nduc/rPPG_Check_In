//! Certificate pinning: a rustls verifier that accepts exactly one leaf certificate, named by the
//! SHA-256 of its DER bytes, and the TCP+TLS connect that uses it. The same scheme as the phone
//! app (phone/.../Links.kt) and the hub's own tests. No host name check and no expiry check: the
//! hub's certificate is self-signed, and what counts is that it is the one the user approved.
//! The handshake signature is still verified, so the server must hold the certificate's key.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

pub fn fingerprint_of(der: &[u8]) -> String {
    Sha256::digest(der)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 64 hex characters, lowercase, from what a person may have typed (spaces, colons, capitals).
pub fn normalize(s: &str) -> Option<String> {
    let t: String = s
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ':')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    (t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())).then_some(t)
}

/// First 8 characters, the hub id.
pub fn hub_id(fp: &str) -> String {
    fp.chars().take(8).collect()
}

/// `f7ed 46fc 89ab ...`, for comparing by eye.
pub fn groups(fp: &str) -> String {
    fp.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `f7ed 46fc`: the short form the kiosk screen shows.
pub fn short(fp: &str) -> String {
    let id = hub_id(fp);
    format!("{} {}", &id[..id.len().min(4)], id.get(4..).unwrap_or(""))
}

#[allow(deprecated)]
pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn schemes(p: &CryptoProvider) -> Vec<SignatureScheme> {
    p.signature_verification_algorithms.supported_schemes()
}

/// Accepts the one certificate whose fingerprint is `fp`; remembers the fingerprint of a
/// certificate it refused, so the caller can tell "wrong certificate" from "no connection".
#[derive(Debug)]
pub struct Pinned {
    fp: String,
    provider: Arc<CryptoProvider>,
    pub refused: Arc<Mutex<Option<String>>>,
}

impl Pinned {
    pub fn new(fp: &str) -> Self {
        Self {
            fp: fp.to_string(),
            provider: provider(),
            refused: Arc::default(),
        }
    }
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let seen = fingerprint_of(end_entity);
        if seen == self.fp {
            Ok(ServerCertVerified::assertion())
        } else {
            *self.refused.lock().unwrap() = Some(seen);
            Err(rustls::Error::General(
                "the certificate is not the pinned one".into(),
            ))
        }
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        schemes(&self.provider)
    }
}

/// First-run probe: takes any certificate and keeps its bytes, so the person can compare the
/// fingerprint. Nothing is sent over such a connection.
#[derive(Debug)]
pub struct Capture {
    provider: Arc<CryptoProvider>,
    pub leaf: Arc<Mutex<Option<Vec<u8>>>>,
}

impl Default for Capture {
    fn default() -> Self {
        Self::new()
    }
}

impl Capture {
    pub fn new() -> Self {
        Self {
            provider: provider(),
            leaf: Arc::default(),
        }
    }
}

impl ServerCertVerifier for Capture {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        *self.leaf.lock().unwrap() = Some(end_entity.to_vec());
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        schemes(&self.provider)
    }
}

fn config(v: Arc<dyn ServerCertVerifier>) -> Arc<ClientConfig> {
    let mut cfg = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .dangerous()
        .with_custom_certificate_verifier(v)
        .with_no_client_auth();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(cfg)
}

/// Why a connection to the hub failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnError {
    /// The server answered with another certificate (its fingerprint is given).
    Mismatch(String),
    /// No connection, or no TLS: the hub is off, the name does not resolve, the port is not TLS.
    Unreachable(String),
}

impl std::fmt::Display for ConnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mismatch(fp) => write!(f, "another certificate answered ({})", short(fp)),
            Self::Unreachable(m) => f.write_str(m),
        }
    }
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);

async fn tcp(host: &str, addr: Option<&str>, port: u16) -> Result<TcpStream, String> {
    let try_one = |h: String| async move {
        let h2 = h.trim_matches(['[', ']']).to_string();
        match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((h2.as_str(), port))).await {
            Ok(Ok(s)) => {
                let _ = s.set_nodelay(true);
                Ok(s)
            }
            Ok(Err(e)) => Err(format!("{h}:{port}: {e}")),
            Err(_) => Err(format!("{h}:{port}: timed out")),
        }
    };
    // The address mDNS gave (IPv4) first, the name only as a fallback. The name can also resolve
    // to the hub's IPv6 address, where a port may accept TCP and then drop TLS (rootless Podman's
    // forwarding of the broker's 9443 did), and on Windows a `.local` name costs ~250 ms a
    // connection while the address costs ~17 ms.
    let (first, second) = match addr {
        Some(a) if a != host => (a.to_string(), Some(host.to_string())),
        _ => (host.to_string(), None),
    };
    match try_one(first).await {
        Ok(s) => Ok(s),
        Err(e) => match second {
            Some(h) => try_one(h).await.map_err(|e2| format!("{e}; {e2}")),
            None => Err(e),
        },
    }
}

fn server_name(host: &str) -> ServerName<'static> {
    ServerName::try_from(host.trim_matches(['[', ']']).to_string())
        .unwrap_or_else(|_| ServerName::try_from("hub.invalid".to_string()).expect("valid name"))
}

/// TCP and TLS to `host:port`, accepting only the certificate with fingerprint `fp`.
pub async fn connect_pinned(
    host: &str,
    addr: Option<&str>,
    port: u16,
    fp: &str,
) -> Result<TlsStream<TcpStream>, ConnError> {
    let v = Arc::new(Pinned::new(fp));
    let refused = v.refused.clone();
    let s = tcp(host, addr, port)
        .await
        .map_err(ConnError::Unreachable)?;
    let res = tokio::time::timeout(
        CONNECT_TIMEOUT,
        TlsConnector::from(config(v)).connect(server_name(host), s),
    )
    .await;
    match res {
        Ok(Ok(t)) => Ok(t),
        Ok(Err(e)) => match refused.lock().unwrap().take() {
            Some(seen) => Err(ConnError::Mismatch(seen)),
            None => Err(ConnError::Unreachable(format!("TLS to {host}:{port}: {e}"))),
        },
        Err(_) => Err(ConnError::Unreachable(format!(
            "TLS to {host}:{port}: timed out"
        ))),
    }
}

/// First-run probe: the fingerprint of the leaf certificate `host:port` presents (the handshake
/// signature is checked, so the server holds that certificate's key; nothing else is trusted).
pub async fn probe(host: &str, addr: Option<&str>, port: u16) -> Result<String, String> {
    let v = Arc::new(Capture::new());
    let leaf = v.leaf.clone();
    let s = tcp(host, addr, port).await?;
    tokio::time::timeout(
        CONNECT_TIMEOUT,
        TlsConnector::from(config(v)).connect(server_name(host), s),
    )
    .await
    .map_err(|_| format!("TLS to {host}:{port}: timed out"))?
    .map_err(|e| format!("{host}:{port} did not complete a TLS handshake: {e}"))?;
    let der = leaf
        .lock()
        .unwrap()
        .take()
        .ok_or("no certificate was sent")?;
    Ok(fingerprint_of(&der))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    pub struct TestCert {
        pub der: Vec<u8>,
        pub key_der: Vec<u8>,
    }

    pub fn make_cert() -> TestCert {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let cert = rcgen::CertificateParams::new(vec!["testhub.local".into()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        TestCert {
            der: cert.der().to_vec(),
            key_der: key.serialize_der(),
        }
    }

    pub fn server_config(c: &TestCert) -> Arc<rustls::ServerConfig> {
        Arc::new(
            rustls::ServerConfig::builder_with_provider(provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(c.der.clone())],
                    rustls::pki_types::PrivateKeyDer::try_from(c.key_der.clone()).unwrap(),
                )
                .unwrap(),
        )
    }

    /// A TLS echo-once server on a free port.
    pub async fn tls_server(c: &TestCert) -> u16 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let acc = tokio_rustls::TlsAcceptor::from(server_config(c));
        tokio::spawn(async move {
            loop {
                let Ok((s, _)) = l.accept().await else { return };
                let acc = acc.clone();
                tokio::spawn(async move {
                    if let Ok(mut t) = acc.accept(s).await {
                        let mut b = [0u8; 4];
                        if t.read_exact(&mut b).await.is_ok() {
                            let _ = t.write_all(&b).await;
                            let _ = t.flush().await;
                        }
                    }
                });
            }
        });
        port
    }

    #[test]
    fn fingerprint_text_forms() {
        // SHA-256 of the empty string
        let fp = fingerprint_of(b"");
        assert_eq!(
            fp,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(hub_id(&fp), "e3b0c442");
        assert_eq!(short(&fp), "e3b0 c442");
        assert!(groups(&fp).starts_with("e3b0 c442 98fc 1c14 "));
        assert_eq!(groups(&fp).split(' ').count(), 16);
        let typed =
            "E3B0 C442:98FC 1C14 9AFB F4C8 996F B924 27AE 41E4 649B 934C A495 991B 7852 B855";
        assert_eq!(normalize(typed).as_deref(), Some(fp.as_str()));
        assert_eq!(normalize("e3b0"), None);
        assert_eq!(normalize(&"g".repeat(64)), None);
    }

    #[test]
    fn verifier_accepts_the_pinned_certificate_only() {
        let a = make_cert();
        let b = make_cert();
        let v = Pinned::new(&fingerprint_of(&a.der));
        let name = ServerName::try_from("whatever").unwrap();
        let now = UnixTime::now();
        assert!(
            v.verify_server_cert(&CertificateDer::from(a.der.clone()), &[], &name, &[], now)
                .is_ok(),
            "the pinned certificate is accepted whatever the name"
        );
        assert!(v.refused.lock().unwrap().is_none());
        let r = v.verify_server_cert(&CertificateDer::from(b.der.clone()), &[], &name, &[], now);
        assert!(r.is_err(), "another certificate is refused");
        assert_eq!(
            v.refused.lock().unwrap().as_deref(),
            Some(fingerprint_of(&b.der).as_str())
        );
    }

    #[tokio::test]
    async fn pinned_connect_and_probe() {
        let a = make_cert();
        let port = tls_server(&a).await;
        let fp = fingerprint_of(&a.der);
        // the probe sees the right fingerprint
        assert_eq!(probe("127.0.0.1", None, port).await.unwrap(), fp);
        // pinned to it: data flows
        let mut s = connect_pinned("127.0.0.1", None, port, &fp).await.unwrap();
        s.write_all(b"ping").await.unwrap();
        let mut b = [0u8; 4];
        s.read_exact(&mut b).await.unwrap();
        assert_eq!(&b, b"ping");
        // pinned to another: refused, and the error names what answered
        let other = fingerprint_of(&make_cert().der);
        assert_eq!(
            connect_pinned("127.0.0.1", None, port, &other).await.err(),
            Some(ConnError::Mismatch(fp))
        );
        // nothing listening: unreachable, not a mismatch
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead = l.local_addr().unwrap().port();
        drop(l);
        assert!(matches!(
            connect_pinned("127.0.0.1", None, dead, &other).await,
            Err(ConnError::Unreachable(_))
        ));
    }
}
