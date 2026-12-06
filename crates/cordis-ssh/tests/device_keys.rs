//! Decisions/0035: a key the device holds logs in by signing, never by
//! handing its private half over, and a person who will not unlock it has
//! declined the login.

#[allow(dead_code)]
mod support;

use std::sync::Arc;

use cordis_ssh::{Connection, DeviceKey, Endpoint, KeyError, SshError, Step};
use russh::keys::signature::Signer;
use russh::keys::ssh_key::{Algorithm, EcdsaCurve, PrivateKey as SshKey, Signature};
use support::{Policy, USER};

/// What the Secure Enclave does, done in memory; `refuses` is a Touch ID
/// declined.
struct Enclave {
    key: SshKey,
    refuses: bool,
}

impl Enclave {
    fn new(refuses: bool) -> Self {
        let algorithm = Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 };
        Self { key: SshKey::random(&mut rand::rng(), algorithm).expect("a key"), refuses }
    }
}

#[async_trait::async_trait]
impl DeviceKey for Enclave {
    fn public_key(&self) -> String {
        self.key.public_key().to_openssh().expect("a line")
    }

    async fn sign(&self, data: &[u8]) -> Result<Vec<u8>, KeyError> {
        if self.refuses {
            return Err(KeyError::Locked);
        }
        let signature: Signature = self.key.try_sign(data).expect("signed");
        let signature = p256::ecdsa::Signature::try_from(&signature).expect("P-256");
        Ok(signature.to_der().as_bytes().to_vec())
    }
}

async fn log_in(key: &Enclave) -> Result<Step, SshError> {
    let line: &'static str = Box::leak(key.public_key().into_boxed_str());
    let (stream, _) = support::start(Policy { accepts_key: Some(line), ..Policy::default() });
    let connection = Connection::connect_over(
        Endpoint::new("fake.cluster", 22),
        stream,
        Arc::new(support::TrustAndRecord::new()),
        support::client_config(),
    )
    .await
    .expect("handshake");
    connection.device_key(USER, key).await
}

#[tokio::test]
async fn a_device_key_logs_in_by_signing() {
    let step = log_in(&Enclave::new(false)).await.expect("a login");
    assert!(matches!(step, Step::Authenticated(_)));
}

#[tokio::test]
async fn a_declined_unlock_is_a_declined_login() {
    assert!(matches!(log_in(&Enclave::new(true)).await, Err(SshError::Declined)));
}
