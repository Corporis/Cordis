//! A key whose private half this process never holds (Decisions/0035): a
//! P-256 key in this device's Secure Enclave, which signs when asked and
//! cannot be read, copied or synced. The login signs through it, and so
//! does the agent OpenSSH is pointed at.

use russh::keys::ssh_key::{PublicKey, Signature};

use crate::KeyError;

/// A P-256 key held elsewhere: its public half, and a signature on request.
#[async_trait::async_trait]
pub trait DeviceKey: Send + Sync {
    /// The public half, as an OpenSSH line (`ecdsa-sha2-nistp256 AAAA…`).
    fn public_key(&self) -> String;

    /// An ECDSA signature over `data` with SHA-256, DER-encoded (X9.62),
    /// as the Security framework gives it. [`KeyError::Locked`] when the
    /// person would not unlock it — a Touch ID declined — which ends the
    /// login as walking away from a prompt does; any other error is why it
    /// could not sign.
    async fn sign(&self, data: &[u8]) -> Result<Vec<u8>, KeyError>;
}

/// A P-256 public key given as SEC1 bytes (`04 ‖ X ‖ Y`, what
/// `SecKeyCopyExternalRepresentation` returns), as an OpenSSH line ending
/// in `comment`: what a [`DeviceKey`] says its public half is.
pub fn p256_public_key(sec1: &[u8], comment: &str) -> Result<String, KeyError> {
    use russh::keys::ssh_key::public::{EcdsaPublicKey, KeyData};
    let unreadable = |error: &dyn std::fmt::Display| KeyError::Unreadable {
        cause: format!("the device key's public half: {error}"),
    };
    let point = EcdsaPublicKey::from_sec1_bytes(sec1).map_err(|e| unreadable(&e))?;
    PublicKey::new(KeyData::Ecdsa(point), comment).to_openssh().map_err(|e| unreadable(&e))
}

/// The key's public half, read.
pub(crate) fn public(key: &dyn DeviceKey) -> Result<PublicKey, String> {
    let public = PublicKey::from_openssh(&key.public_key()).map_err(|error| error.to_string())?;
    match public.algorithm() {
        russh::keys::Algorithm::Ecdsa { curve: russh::keys::EcdsaCurve::NistP256 } => Ok(public),
        other => Err(format!("a device key is P-256, not {other}")),
    }
}

/// `data` signed by `key`, as SSH writes a signature: the algorithm's name
/// and its blob, each a string.
pub(crate) async fn ssh_signature(key: &dyn DeviceKey, data: &[u8]) -> Result<Vec<u8>, KeyError> {
    let der = key.sign(data).await?;
    let unreadable = |error: &dyn std::fmt::Display| KeyError::Unreadable {
        cause: format!("the device key's signature: {error}"),
    };
    let signature = p256::ecdsa::Signature::from_der(&der).map_err(|e| unreadable(&e))?;
    let signature = Signature::try_from(signature).map_err(|e| unreadable(&e))?;
    russh::keys::ssh_encoding::Encode::encode_vec(&signature).map_err(|e| unreadable(&e))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use russh::keys::signature::Signer;
    use russh::keys::ssh_key::{Algorithm, EcdsaCurve, PrivateKey};

    /// A device key in memory, for tests: what the Enclave does, done here.
    pub struct Software(pub PrivateKey);

    impl Software {
        pub fn new() -> Self {
            let algorithm = Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 };
            Self(PrivateKey::random(&mut rand::rng(), algorithm).expect("a P-256 key"))
        }
    }

    #[async_trait::async_trait]
    impl DeviceKey for Software {
        fn public_key(&self) -> String {
            self.0.public_key().to_openssh().expect("a line")
        }

        async fn sign(&self, data: &[u8]) -> Result<Vec<u8>, KeyError> {
            let signature: Signature = self.0.try_sign(data).expect("signed");
            let signature = p256::ecdsa::Signature::try_from(&signature).expect("P-256");
            Ok(signature.to_der().as_bytes().to_vec())
        }
    }

    #[tokio::test]
    async fn a_der_signature_becomes_one_ssh_verifies() {
        use russh::keys::signature::Verifier;
        use russh::keys::ssh_encoding::Decode;
        let key = Software::new();
        let encoded = ssh_signature(&key, b"to sign").await.expect("signed");
        let signature = Signature::decode(&mut encoded.as_slice()).expect("an SSH signature");
        let public = public(&key).expect("P-256");
        assert!(Verifier::verify(public.key_data(), b"to sign", &signature).is_ok());
    }

    #[test]
    fn a_sec1_point_is_the_same_public_key_as_an_openssh_line() {
        let key = Software::new();
        let point = match key.0.public_key().key_data() {
            russh::keys::ssh_key::public::KeyData::Ecdsa(point) => point.as_sec1_bytes().to_vec(),
            _ => unreachable!("P-256"),
        };
        let line = p256_public_key(&point, "phone").expect("a line");
        assert!(line.ends_with(" phone"));
        assert_eq!(public(&Software::new()).map(|_| ()), Ok(()));
        let read = PublicKey::from_openssh(&line).expect("reads back");
        assert_eq!(read.key_data(), key.0.public_key().key_data());
        assert!(p256_public_key(&[4, 1, 2], "x").is_err());
    }

    #[test]
    fn only_a_p256_key_is_a_device_key() {
        struct Ed;
        #[async_trait::async_trait]
        impl DeviceKey for Ed {
            fn public_key(&self) -> String {
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMz3v3bSTssM93NqrdibOUcsvOUOLrxtLxgdPIZCau0b"
                    .into()
            }
            async fn sign(&self, _: &[u8]) -> Result<Vec<u8>, KeyError> {
                Err(KeyError::Locked)
            }
        }
        assert!(public(&Ed).is_err());
    }
}
