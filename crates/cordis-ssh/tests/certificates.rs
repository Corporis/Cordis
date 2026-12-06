//! Decisions/0036: a user certificate logs in where its authority is
//! trusted, and a host certificate is checked against the authorities the
//! verifier names before the verifier hears of the key.

#[allow(dead_code)]
mod support;

use std::sync::{Arc, Mutex};

use cordis_ssh::{Connection, Endpoint, HostKey, HostVerifier, PrivateKey, Step, Verdict};
use russh::keys::ssh_key::{
    Algorithm, PrivateKey as SshKey,
    certificate::{Builder, CertType},
};
use support::{CLIENT_KEY, HOST_KEY, Policy, USER};

const HOST: &str = "fake.cluster";

/// A new authority, and the certificate it signs for `public`.
fn certify(
    public: &russh::keys::ssh_key::PublicKey,
    kind: CertType,
    who: &str,
) -> (String, String) {
    let authority = SshKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("a CA");
    let mut builder =
        Builder::new_with_random_nonce(&mut rand::rng(), public, 0, u64::MAX).expect("dates");
    builder.cert_type(kind).expect("type").key_id("test").expect("id");
    builder.valid_principal(who).expect("principal");
    let certificate = builder.sign(&authority).expect("signed").to_openssh().expect("a line");
    (authority.public_key().to_openssh().expect("a line"), certificate)
}

/// Trusts what it is given, after recording it; names `authorities`.
struct Authorities {
    authorities: Vec<String>,
    seen: Arc<Mutex<Vec<HostKey>>>,
}

#[async_trait::async_trait]
impl HostVerifier for Authorities {
    async fn verify(&self, _: &Endpoint, key: &HostKey) -> Verdict {
        self.seen.lock().unwrap().push(key.clone());
        Verdict::Trusted
    }

    fn authorities(&self, _: &Endpoint) -> Vec<String> {
        self.authorities.clone()
    }
}

async fn connect(
    policy: Policy,
    authorities: Vec<String>,
) -> (Connection, Arc<Mutex<Vec<HostKey>>>) {
    let (stream, _) = support::start(policy);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let verifier = Arc::new(Authorities { authorities, seen: Arc::clone(&seen) });
    let connection = Connection::connect_over(
        Endpoint::new(HOST, 22),
        stream,
        verifier,
        support::client_config(),
    )
    .await
    .expect("handshake");
    (connection, seen)
}

#[tokio::test]
async fn a_user_certificate_logs_in_where_its_authority_is_trusted() {
    let key = SshKey::from_openssh(CLIENT_KEY).expect("the test key");
    let (authority, certificate) = certify(key.public_key(), CertType::User, USER);
    let policy = Policy { trusts_user_ca: Some(authority), ..Policy::default() };
    let key = PrivateKey::parse(CLIENT_KEY, None).expect("the key");
    let Ok(certified) = key.with_certificate(&certificate) else {
        panic!("the certificate is this key's");
    };
    assert!(certified.certificate().is_some_and(|info| info.valid_before.is_none()));
    let (connection, _) = connect(policy.clone(), Vec::new()).await;
    let step = connection.private_key(USER, &certified, None).await.expect("a login");
    assert!(matches!(step, Step::Authenticated(_)), "the certificate is accepted");
    let plain = PrivateKey::parse(CLIENT_KEY, None).expect("the key");
    let (connection, _) = connect(policy, Vec::new()).await;
    let step = connection.private_key(USER, &plain, None).await.expect("an answer");
    assert!(!matches!(step, Step::Authenticated(_)), "the bare key is not authorized");
}

#[test]
fn a_certificate_for_another_key_is_refused() {
    let other = SshKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("a key");
    let (_, certificate) = certify(other.public_key(), CertType::User, USER);
    let key = PrivateKey::parse(CLIENT_KEY, None).expect("the key");
    assert!(key.with_certificate(&certificate).is_err());
}

#[tokio::test]
async fn a_host_certificate_from_a_named_authority_is_vouched_for() {
    let host = SshKey::from_openssh(HOST_KEY).expect("the host key");
    let (authority, certificate) = certify(host.public_key(), CertType::Host, HOST);
    let policy = Policy { host_certificate: Some(certificate), ..Policy::default() };

    let (_, seen) = connect(policy.clone(), vec![authority]).await;
    let key = seen.lock().unwrap()[0].clone();
    assert!(key.authority.as_deref().is_some_and(|ca| ca.starts_with("SHA256:")));
    assert_eq!(key.certificate_problem, None);
    assert_eq!(key.fingerprint, support::HOST_FINGERPRINT, "still the host's own key");

    let (stranger, _) = certify(host.public_key(), CertType::Host, HOST);
    let (_, seen) = connect(policy.clone(), vec![stranger]).await;
    let key = seen.lock().unwrap()[0].clone();
    assert_eq!(key.authority, None);
    assert!(key.certificate_problem.is_some(), "not the authority that signed it");

    // With no authority named, nothing is asked for and the bare key is seen.
    let (_, seen) = connect(policy, Vec::new()).await;
    let key = seen.lock().unwrap()[0].clone();
    assert_eq!((key.authority, key.certificate_problem), (None, None));
}
