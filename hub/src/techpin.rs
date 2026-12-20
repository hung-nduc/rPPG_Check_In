//! The technician PIN of docs/PROTOCOL.md section 15.7: the hub keeps only a salted PBKDF2 hash
//! (`<data>/tech_pin.json`) and hands it to the paired phones, which check the PIN themselves.

use std::path::Path;

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;

use crate::security::{ct_eq, random_bytes};

pub const ITERATIONS: u32 = 100_000;
pub const SALT_LEN: usize = 16;
pub const HASH_LEN: usize = 32;
pub const MIN_DIGITS: usize = 4;
pub const MAX_DIGITS: usize = 8;
pub const FILE: &str = "tech_pin.json";

/// 4 to 8 ASCII digits.
pub fn valid_pin(pin: &str) -> bool {
    (MIN_DIGITS..=MAX_DIGITS).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit())
}

/// What is stored and sent: base64 (standard alphabet, padded) salt and hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinRecord {
    pub salt: String,
    pub iter: u32,
    pub hash: String,
}

pub(crate) fn derive(pin: &str, salt: &[u8], iter: u32) -> [u8; HASH_LEN] {
    let mut out = [0u8; HASH_LEN];
    pbkdf2::pbkdf2_hmac::<Sha256>(pin.as_bytes(), salt, iter, &mut out);
    out
}

impl PinRecord {
    /// A record for `pin` with a given salt (tests) .
    pub fn with_salt(pin: &str, salt: &[u8; SALT_LEN]) -> Self {
        Self {
            salt: STANDARD.encode(salt),
            iter: ITERATIONS,
            hash: STANDARD.encode(derive(pin, salt, ITERATIONS)),
        }
    }

    /// A record for `pin` with a fresh random salt.
    pub fn new(pin: &str) -> Result<Self> {
        if !valid_pin(pin) {
            bail!("the PIN must be {MIN_DIGITS} to {MAX_DIGITS} digits");
        }
        Ok(Self::with_salt(pin, &random_bytes::<SALT_LEN>()))
    }

    pub fn verify(&self, pin: &str) -> bool {
        let Ok(salt) = STANDARD.decode(&self.salt) else {
            return false;
        };
        ct_eq(&STANDARD.encode(derive(pin, &salt, self.iter)), &self.hash)
    }

    /// The `rppg/ctrl/phone_pin` payload.
    pub fn payload(rec: Option<&Self>) -> Value {
        json!({"pin": rec.map(|r| json!({"salt": r.salt, "iter": r.iter, "hash": r.hash}))})
    }
}

pub fn load(dir: &Path) -> Option<PinRecord> {
    let text = std::fs::read_to_string(dir.join(FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn save(dir: &Path, rec: &PinRecord) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(FILE);
    crate::tls::write_private(&path, serde_json::to_string(rec)?.as_bytes())
        .with_context(|| format!("writing {}", path.display()))
}

pub fn clear(dir: &Path) -> Result<()> {
    match std::fs::remove_file(dir.join(FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same vector is in phone/.../TechPinTest.kt: PBKDF2-HMAC-SHA256, 100000 rounds, from
    /// Python's hashlib.pbkdf2_hmac.
    pub const VECTOR_PIN: &str = "1234";
    pub const VECTOR_SALT: &str = "AAECAwQFBgcICQoLDA0ODw==";
    pub const VECTOR_HASH: &str = "hp5sg1DFvrCsw5n7qsO2DSIEM4lrJqZHc00NjxWG4fo=";

    #[test]
    fn pin_shape() {
        for ok in ["1234", "00000000", "987654"] {
            assert!(valid_pin(ok), "{ok}");
        }
        for bad in ["", "123", "123456789", "12a4", "12 34", "１２３４", "-1234"] {
            assert!(!valid_pin(bad), "{bad}");
        }
    }

    #[test]
    fn shared_test_vector() {
        let salt: [u8; SALT_LEN] = core::array::from_fn(|i| i as u8);
        let r = PinRecord::with_salt(VECTOR_PIN, &salt);
        assert_eq!(r.salt, VECTOR_SALT);
        assert_eq!(r.hash, VECTOR_HASH);
        assert_eq!(r.iter, 100_000);
        assert!(r.verify("1234"));
        assert!(!r.verify("1235"));
    }

    #[test]
    fn new_records_use_fresh_salts_and_refuse_bad_pins() {
        let a = PinRecord::new("4821").unwrap();
        let b = PinRecord::new("4821").unwrap();
        assert_ne!(a.salt, b.salt);
        assert_eq!(STANDARD.decode(&a.salt).unwrap().len(), SALT_LEN);
        assert_eq!(STANDARD.decode(&a.hash).unwrap().len(), HASH_LEN);
        assert!(a.verify("4821") && b.verify("4821") && !a.verify("4822"));
        assert!(PinRecord::new("12").is_err());
        assert!(PinRecord::new("abcd").is_err());
    }

    #[test]
    fn file_round_trip_never_holds_the_pin() {
        let dir = std::env::temp_dir().join(format!("rppg-pin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(load(&dir).is_none());
        let r = PinRecord::new("2468").unwrap();
        save(&dir, &r).unwrap();
        assert_eq!(load(&dir), Some(r));
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(!text.contains("2468"));
        clear(&dir).unwrap();
        clear(&dir).unwrap();
        assert!(load(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn payloads() {
        assert_eq!(PinRecord::payload(None), json!({"pin": null}));
        let r = PinRecord::with_salt("1234", &core::array::from_fn(|i| i as u8));
        let p = PinRecord::payload(Some(&r));
        assert_eq!(p["pin"]["iter"], 100_000);
        assert_eq!(p["pin"]["hash"], VECTOR_HASH);
    }
}
