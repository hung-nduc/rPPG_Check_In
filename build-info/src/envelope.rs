//! The envelope of the `X-Rppg-Build` header and the verdict on it.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

/// The header that carries the envelope (lower case, as HTTP libraries want it).
pub const HEADER: &str = "x-rppg-build";
/// A longer header is not read.
pub const MAX_HEADER: usize = 2048;
/// What the signature is over: this, then the card's exact text.
pub const SIGNED_PREFIX: &str = "rppg-build-card-v1\n";

/// An Ed25519 public key.
pub type Key = [u8; 32];

const PUBLIC_PEM: &str = include_str!("../build-key.pub.pem");

/// The public key of the build cards (`build-key.pub.pem`, committed).
pub fn committed_key() -> Key {
    key_from_pem(PUBLIC_PEM).expect("build-key.pub.pem is an Ed25519 public key")
}

/// The raw key of an SPKI PEM: 12 bytes of header, then the 32 bytes of the key.
pub fn key_from_pem(pem: &str) -> Option<Key> {
    let b64: String = pem.lines().filter(|l| !l.starts_with('-')).collect();
    let der = STANDARD.decode(b64.trim()).ok()?;
    let key = der.strip_prefix(&[
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
    ])?;
    key.try_into().ok()
}

/// The signed part, read from the card's text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub v: u32,
    pub role: String,
    pub arch: String,
    pub version: String,
    pub commit: String,
    pub dirty: bool,
    pub built_ms: i64,
    pub proto: u32,
    pub release: u32,
}

/// The header's content. `os` and `arch` are read at run time and are not signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    /// The card's exact text: what was signed.
    pub card: String,
    /// Base64 (standard, padded), or empty for an unsigned build.
    pub sig: String,
    pub os: String,
    pub arch: String,
}

/// The card compiled into a program (see the `embedded!` macro).
#[derive(Debug, Clone, Copy)]
pub struct Embedded {
    pub card: &'static str,
    pub sig: &'static str,
}

impl Embedded {
    /// The envelope of this program on this machine.
    pub fn envelope(&self) -> Envelope {
        Envelope {
            card: self.card.to_string(),
            sig: self.sig.to_string(),
            os: crate::os_name(),
            arch: crate::arch_name().to_string(),
        }
    }
}

impl Envelope {
    /// The header's value.
    pub fn encode(&self) -> String {
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(self).unwrap_or_default())
    }

    pub fn decode(header: &str) -> Option<Self> {
        if header.len() > MAX_HEADER {
            return None;
        }
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).ok()?).ok()
    }

    fn signed_by(&self, key: &Key) -> bool {
        let Ok(sig) = STANDARD.decode(&self.sig) else {
            return false;
        };
        let msg = [SIGNED_PREFIX.as_bytes(), self.card.as_bytes()].concat();
        UnparsedPublicKey::new(&ED25519, key)
            .verify(&msg, &sig)
            .is_ok()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// Signed with our key, for the expected role and the reported architecture.
    Valid,
    Wrong,
    /// No envelope, or an unsigned build.
    Missing,
}

/// An envelope as received, judged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub verdict: Verdict,
    /// What the card says, signed or not.
    pub card: Option<Card>,
    pub os: String,
    pub arch: String,
}

impl Checked {
    /// The release that counts: that of a valid card, else 0.
    pub fn release(&self) -> u32 {
        match (&self.verdict, &self.card) {
            (Verdict::Valid, Some(c)) => c.release,
            _ => 0,
        }
    }

    /// Too old when the hub accepts nothing below `min` (0: everything is accepted).
    pub fn below(&self, min: u32) -> bool {
        min > 0 && (self.verdict != Verdict::Valid || self.release() < min)
    }
}

/// Reads and judges a header from a program that should be of `role`.
pub fn check(header: Option<&str>, role: &str, key: &Key) -> Checked {
    let envelope = header.and_then(Envelope::decode);
    let Some(e) = envelope else {
        return Checked {
            verdict: if header.is_some() {
                Verdict::Wrong
            } else {
                Verdict::Missing
            },
            card: None,
            os: String::new(),
            arch: String::new(),
        };
    };
    let card: Option<Card> = serde_json::from_str(&e.card).ok();
    let verdict = if e.sig.is_empty() {
        Verdict::Missing
    } else if card
        .as_ref()
        .is_some_and(|c| c.v == 1 && c.role == role && (c.arch == "any" || c.arch == e.arch))
        && e.signed_by(key)
    {
        Verdict::Valid
    } else {
        Verdict::Wrong
    };
    Checked {
        verdict,
        card,
        os: e.os.chars().take(64).collect(),
        arch: e.arch.chars().take(16).collect(),
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;
    use crate::testing::{TestKey, card_text};

    fn env(sig: String, card: String, arch: &str) -> String {
        Envelope {
            card,
            sig,
            os: "Debian 13".into(),
            arch: arch.into(),
        }
        .encode()
    }

    #[test]
    fn verdicts() {
        let k = TestKey::new();
        let card = card_text("display", "x86_64", 3);
        let sig = k.sign(&card);
        let c = |h: &str, role: &str| check(Some(h), role, &k.public());

        let ok = c(&env(sig.clone(), card.clone(), "x86_64"), "display");
        assert_eq!((ok.verdict, ok.release()), (Verdict::Valid, 3));
        assert_eq!(ok.os, "Debian 13");
        assert!(!ok.below(0) && !ok.below(3) && ok.below(4));

        // altered card, wrong role, wrong arch, another key
        let altered = card.replace("\"release\":3", "\"release\":9");
        assert_ne!(altered, card);
        for h in [
            env(sig.clone(), altered, "x86_64"),
            env(sig.clone(), card.clone(), "aarch64"),
        ] {
            let r = c(&h, "display");
            assert_eq!((r.verdict, r.release()), (Verdict::Wrong, 0));
            assert!(r.below(1));
        }
        let h = env(sig.clone(), card.clone(), "x86_64");
        assert_eq!(c(&h, "phone").verdict, Verdict::Wrong);
        assert_eq!(
            check(Some(&h), "display", &TestKey::new().public()).verdict,
            Verdict::Wrong
        );

        // unsigned, absent, garbage, oversize
        let r = c(&env(String::new(), card.clone(), "x86_64"), "display");
        assert_eq!(r.verdict, Verdict::Missing);
        assert!(r.card.is_some() && r.below(1) && !r.below(0));
        assert_eq!(
            check(None, "display", &k.public()).verdict,
            Verdict::Missing
        );
        assert_eq!(c("not base64 !", "display").verdict, Verdict::Wrong);
        let huge = env(sig, "x".repeat(MAX_HEADER), "x86_64");
        assert!(Envelope::decode(&huge).is_none());
        assert_eq!(c(&huge, "display").verdict, Verdict::Wrong);

        // a phone's card fits any architecture
        let card = card_text("phone", "any", 1);
        let h = env(k.sign(&card), card, "aarch64");
        assert_eq!(c(&h, "phone").verdict, Verdict::Valid);
    }

    /// The shared vector (made with a throwaway key that is nowhere in the repo).
    #[test]
    fn shared_test_vector() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../../test-vectors/build-card.json")).unwrap();
        let s = |k: &str| v[k].as_str().unwrap().to_string();
        let key = key_from_pem(&s("public_key_pem")).unwrap();
        let e = Envelope::decode(&s("header")).unwrap();
        assert_eq!((e.card.clone(), e.sig.clone()), (s("card"), s("sig")));
        let r = check(Some(&s("header")), &s("role"), &key);
        assert_eq!(r.verdict, Verdict::Valid);
        // it is not one of ours
        assert_eq!(
            check(Some(&s("header")), &s("role"), &committed_key()).verdict,
            Verdict::Wrong
        );
    }

    #[test]
    fn the_committed_key_reads() {
        assert_ne!(committed_key(), [0; 32]);
    }
}
