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

#[derive(Clone, PartialEq, Eq)]
pub struct Totp {
    secret: Vec<u8>,
    algorithm: Algorithm,
    digits: u32,
    period: u64,
}

/// Everything but the seed, which is the second factor itself.
impl std::fmt::Debug for Totp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Totp")
            .field("algorithm", &self.algorithm)
            .field("digits", &self.digits)
            .field("period", &self.period)
            .finish_non_exhaustive()
    }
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

    /// `TOTP(importing:)`: a base32 seed as an authenticator shows it, or an
    /// `otpauth://totp/…` URI. Held to the limits a stored seed is.
    pub fn importing(text: &str) -> Option<Self> {
        let text = text.trim();
        let (seed, algorithm, digits, period) = if text.to_lowercase().starts_with("otpauth:") {
            from_uri(text)?
        } else {
            (text.to_owned(), Algorithm::Sha1, 6, 30)
        };
        let secret = base32(&seed)?;
        (matches!(digits, 6 | 8) && (15..=120).contains(&period)).then_some(Self {
            secret,
            algorithm,
            digits,
            period,
        })
    }

    /// What the keychain and a synchronized record hold (`TOTP.stored`):
    /// the seed as JSON with its keys in order, the same on every device.
    pub fn stored_text(&self) -> String {
        let algorithm = match self.algorithm {
            Algorithm::Sha1 => "SHA1",
            Algorithm::Sha256 => "SHA256",
            Algorithm::Sha512 => "SHA512",
        };
        serde_json::json!({
            "algorithm": algorithm,
            "digits": self.digits,
            "period": self.period,
            "secret": STANDARD.encode(&self.secret),
        })
        .to_string()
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

/// The seed and settings an `otpauth://totp/` URI names. Every parameter
/// once; `secret` required.
fn from_uri(text: &str) -> Option<(String, Algorithm, u32, u64)> {
    let uri = url::Url::parse(text).ok()?;
    if uri.scheme() != "otpauth" || uri.host_str() != Some("totp") {
        return None;
    }
    let pairs: Vec<(String, String)> = uri.query_pairs().into_owned().collect();
    let mut names: Vec<&str> = pairs.iter().map(|(name, _)| name.as_str()).collect();
    names.sort_unstable();
    if names.windows(2).any(|two| two[0] == two[1]) {
        return None;
    }
    let value = |name: &str| pairs.iter().find(|(key, _)| key == name).map(|(_, v)| v.as_str());
    let algorithm = match value("algorithm").map(str::to_uppercase).as_deref() {
        None | Some("SHA1") => Algorithm::Sha1,
        Some("SHA256") => Algorithm::Sha256,
        Some("SHA512") => Algorithm::Sha512,
        Some(_) => return None,
    };
    let digits = value("digits").map_or(Some(6), |v| v.parse().ok())?;
    let period = value("period").map_or(Some(30), |v| v.parse().ok())?;
    Some((value("secret")?.to_owned(), algorithm, digits, period))
}

/// RFC 4648 base32, spaces ignored, padding only at the end, no stray bits;
/// at least ten bytes.
fn base32(text: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let (mut buffer, mut bits, mut padded) = (0u32, 0u32, false);
    let mut bytes = Vec::new();
    for character in text.to_uppercase().chars().filter(|c| !c.is_whitespace()) {
        if character == '=' {
            padded = true;
            continue;
        }
        let value = ALPHABET.iter().position(|letter| char::from(*letter) == character);
        let value = value.filter(|_| !padded)?;
        buffer = (buffer << 5) | value as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.push(((buffer >> bits) & 0xFF) as u8);
        }
        buffer &= (1 << bits) - 1;
    }
    (bytes.len() >= 10 && bits < 5 && buffer == 0).then_some(bytes)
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

    /// The seed is never printed: a log line with a `Totp` in it is not one
    /// with the second factor in it.
    #[test]
    fn debug_never_shows_the_seed() {
        let printed = format!("{:?}", seed(b"12345678901234567890", "SHA1"));
        assert!(!printed.contains("MTIzNDU2") && !printed.contains("49, 50"), "{printed}");
        assert!(printed.contains("Sha1") && printed.contains("digits: 8"), "{printed}");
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
    fn a_typed_seed_or_uri_is_imported_and_stored_as_the_mac_stores_it() {
        // "12345678901234567890" in base32, as an authenticator shows it.
        let typed = Totp::importing(" gezd gnbv gy3t qojq gezd gnbv gy3t qojq ").unwrap();
        assert_eq!(typed.code(59), "287082");
        let stored = typed.stored_text();
        assert_eq!(
            stored,
            r#"{"algorithm":"SHA1","digits":6,"period":30,"secret":"MTIzNDU2Nzg5MDEyMzQ1Njc4OTA="}"#
        );
        assert_eq!(Totp::stored(&stored), Some(typed));
        let uri =
            "otpauth://totp/Example:ada?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=8&issuer=X";
        assert_eq!(Totp::importing(uri).unwrap().code(59), "94287082");
    }

    #[test]
    fn a_seed_that_is_not_one_is_not_imported() {
        for bad in [
            "",
            "GEZDGNBV",                          // too short
            "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJ1",  // not base32
            "GEZDGNBVGY3TQOJQ=GEZDGNBVGY3TQOJQ", // padding inside
            "otpauth://hotp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ",
            "otpauth://totp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=7",
            "otpauth://totp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&period=5",
            "otpauth://totp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&algorithm=MD5",
            "otpauth://totp/x?secret=A&secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ",
            "otpauth://totp/x?digits=6",
        ] {
            assert!(Totp::importing(bad).is_none(), "{bad}");
        }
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
