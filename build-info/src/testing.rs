//! A throwaway signing key, made in memory, for tests.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};

use crate::{Envelope, Key, SIGNED_PREFIX};

pub struct TestKey(Ed25519KeyPair);

/// The text of a card as `tools/stamp.mjs` writes it.
pub fn card_text(role: &str, arch: &str, release: u32) -> String {
    format!(
        "{{\"v\":1,\"role\":\"{role}\",\"arch\":\"{arch}\",\"version\":\"0.2.0\",\
         \"commit\":\"{}\",\"dirty\":false,\"built_ms\":1798110000000,\"proto\":1,\
         \"release\":{release}}}",
        "0123456789abcdef0123456789abcdef01234567"
    )
}

impl TestKey {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).expect("random");
        Self(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("a fresh key"))
    }

    pub fn public(&self) -> Key {
        self.0.public_key().as_ref().try_into().expect("32 bytes")
    }

    pub fn sign(&self, card: &str) -> String {
        let msg = [SIGNED_PREFIX.as_bytes(), card.as_bytes()].concat();
        STANDARD.encode(self.0.sign(&msg).as_ref())
    }

    /// A signed envelope of a program of `role` built for `arch`, running on `arch` (a phone's
    /// "any" card: on aarch64).
    pub fn envelope(&self, role: &str, arch: &str, release: u32) -> Envelope {
        let card = card_text(role, arch, release);
        Envelope {
            sig: self.sign(&card),
            card,
            os: "TestOS 1".into(),
            arch: if arch == "any" { "aarch64" } else { arch }.into(),
        }
    }
}
