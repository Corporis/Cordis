//! Create SSH Key: the key the Mac app makes (`DeviceCredentialStore.generateSSHKey`).
//!
//! A P-256 key, kept as PKCS#8 PEM — what CryptoKit's `pemRepresentation`
//! writes and what a login reads — with its public half in OpenSSH's
//! `authorized_keys` form, named after the keychain item that holds it.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use p256::elliptic_curve::Generate;
use p256::elliptic_curve::sec1::ToSec1Point;
use p256::pkcs8::{EncodePrivateKey, LineEnding};

const ALGORITHM: &str = "ecdsa-sha2-nistp256";
const CURVE: &str = "nistp256";

/// A key just made. The private half is wiped when this is dropped, and
/// never printed: `Debug` names only the public half.
pub struct GeneratedKey {
    pub private_pem: p256::elliptic_curve::zeroize::Zeroizing<String>,
    /// `ecdsa-sha2-nistp256 <blob> tether-<secret>`.
    pub public: String,
}

impl std::fmt::Debug for GeneratedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeneratedKey").field("public", &self.public).finish_non_exhaustive()
    }
}

/// A new key from the system's random source. `secret` is the keychain
/// item it will be kept in, which its public half carries as its comment.
pub fn generate(secret: &str) -> Result<GeneratedKey, String> {
    let key = p256::SecretKey::try_generate()
        .map_err(|_| "The system could not supply randomness for a key.".to_owned())?;
    let private_pem = key
        .to_pkcs8_pem(LineEnding::LF)
        .map_err(|_| "The new key could not be written.".to_owned())?;
    let point = key.public_key().to_sec1_point(false);
    Ok(GeneratedKey { private_pem, public: public_line(point.as_bytes(), secret) })
}

/// The OpenSSH line for an uncompressed P-256 point.
fn public_line(point: &[u8], secret: &str) -> String {
    let mut blob = Vec::with_capacity(4 * 3 + ALGORITHM.len() + CURVE.len() + point.len());
    for field in [ALGORITHM.as_bytes(), CURVE.as_bytes(), point] {
        let length = u32::try_from(field.len()).expect("a field of a public key fits in u32");
        blob.extend_from_slice(&length.to_be_bytes());
        blob.extend_from_slice(field);
    }
    format!("{ALGORITHM} {} tether-{secret}", STANDARD.encode(blob))
}

#[cfg(test)]
mod tests {
    use p256::pkcs8::DecodePrivateKey;

    use super::*;

    /// The fields of an OpenSSH public key blob.
    fn fields(blob: &[u8]) -> Vec<Vec<u8>> {
        let mut rest = blob;
        let mut out = Vec::new();
        while rest.len() >= 4 {
            let length = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
            out.push(rest[4..4 + length].to_vec());
            rest = &rest[4 + length..];
        }
        assert!(rest.is_empty(), "nothing after the last field");
        out
    }

    #[test]
    fn a_new_key_is_pkcs8_with_its_public_half_named_after_its_item() {
        let key = generate("S1").unwrap();
        assert!(key.private_pem.starts_with("-----BEGIN PRIVATE KEY-----\n"));
        assert!(key.private_pem.trim_end().ends_with("-----END PRIVATE KEY-----"));
        let parts: Vec<&str> = key.public.split(' ').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!((parts[0], parts[2]), (ALGORITHM, "tether-S1"));
        let blob = fields(&STANDARD.decode(parts[1]).unwrap());
        assert_eq!(blob[0], ALGORITHM.as_bytes());
        assert_eq!(blob[1], CURVE.as_bytes());
        // The public half is the private half's.
        let read = p256::SecretKey::from_pkcs8_pem(&key.private_pem).unwrap();
        assert_eq!(blob[2], read.public_key().to_sec1_point(false).as_bytes());
        assert_eq!(blob[2].len(), 65);
        assert!(!format!("{key:?}").contains("PRIVATE"), "Debug never shows the key");
    }

    #[test]
    fn two_keys_are_two_keys() {
        assert_ne!(generate("A").unwrap().public, generate("A").unwrap().public);
    }
}
