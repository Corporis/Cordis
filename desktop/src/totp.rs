//! A one-time code from a seed this device keeps: the Mac `TOTP` (RFC 6238).
//!
//! The keychain holds the seed as the Mac app's JSON — `secret` (base64),
//! `algorithm`, `digits`, `period` — checked again on the way in: what
//! arrives from elsewhere is not trusted.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha1::Sha1;
use sha2::{Sha256, Sha512};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Algorithm {
    Sha1,
    Sha256,
    Sha512,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Totp {
    secret: Vec<u8>,
    algorithm: Algorithm,
    digits: u32,
    period: u64,
}

impl Totp {
    /// `TOTP(stored:)`: at least ten bytes of seed, 6 or 8 digits, 15–120 seconds.
    pub fn stored(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        let secret = STANDARD.decode(value["secret"].as_str()?).ok()?;
        let algorithm = match value["algorithm"].as_str().unwrap_or("SHA1") {
            "SHA1" => Algorithm::Sha1,
            "SHA256" => Algorithm::Sha256,
            "SHA512" => Algorithm::Sha512,
            _ => return None,
        };
        let digits = value["digits"].as_u64().unwrap_or(6) as u32;
        let period = value["period"].as_u64().unwrap_or(30);
        (secret.len() >= 10 && matches!(digits, 6 | 8) && (15..=120).contains(&period))
            .then_some(Self { secret, algorithm, digits, period })
    }

    /// The code at `seconds` since 1970.
    pub fn code(&self, seconds: u64) -> String {
        let counter = (seconds / self.period).to_be_bytes();
        let digest = match self.algorithm {
            Algorithm::Sha1 => mac::<Hmac<Sha1>>(&self.secret, &counter),
            Algorithm::Sha256 => mac::<Hmac<Sha256>>(&self.secret, &counter),
            Algorithm::Sha512 => mac::<Hmac<Sha512>>(&self.secret, &counter),
        };
        let offset = usize::from(digest.last().copied().unwrap_or(0) & 15);
        let truncated =
            digest[offset..offset + 4].iter().fold(0u32, |acc, byte| (acc << 8) | u32::from(*byte))
                & 0x7fff_ffff;
        let divisor = 10u32.pow(self.digits);
        format!("{:0width$}", truncated % divisor, width = self.digits as usize)
    }

    pub fn now(&self) -> String {
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.code(seconds)
    }
}

fn mac<M: Mac + hmac::digest::KeyInit>(key: &[u8], message: &[u8]) -> Vec<u8> {
    let mut mac =
        <M as hmac::digest::KeyInit>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(message);
    mac.finalize().into_bytes().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(secret: &[u8], algorithm: &str) -> Totp {
        let json = format!(
            r#"{{"algorithm":"{algorithm}","digits":8,"period":30,"secret":"{}"}}"#,
            STANDARD.encode(secret)
        );
        Totp::stored(&json).unwrap()
    }

    // RFC 6238, appendix B.
    #[test]
    fn the_rfc_vectors() {
        let sha1 = seed(b"12345678901234567890", "SHA1");
        let sha256 = seed(b"12345678901234567890123456789012", "SHA256");
        let sha512 =
            seed(b"1234567890123456789012345678901234567890123456789012345678901234", "SHA512");
        assert_eq!(sha1.code(59), "94287082");
        assert_eq!(sha256.code(59), "46119246");
        assert_eq!(sha512.code(59), "90693936");
        assert_eq!(sha1.code(1_111_111_109), "07081804");
        assert_eq!(sha1.code(20_000_000_000), "65353130");
    }

    #[test]
    fn a_seed_outside_the_mac_limits_is_refused() {
        let short = format!(r#"{{"secret":"{}"}}"#, STANDARD.encode(b"short"));
        assert!(Totp::stored(&short).is_none());
        let digits =
            format!(r#"{{"secret":"{}","digits":7}}"#, STANDARD.encode(b"12345678901234567890"));
        assert!(Totp::stored(&digits).is_none());
        assert!(Totp::stored("not json").is_none());
        let six = format!(r#"{{"secret":"{}"}}"#, STANDARD.encode(b"12345678901234567890"));
        assert_eq!(Totp::stored(&six).unwrap().code(59), "287082");
    }
}
