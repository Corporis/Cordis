//! This machine as a host: a client with an authorized key gets a shell the
//! caller serves, both ways; a key not named, or a password, gets nothing.

#[allow(dead_code)] // the fake host and its scripts are other tests'; this one needs the keys
mod support;

use std::sync::Arc;
use std::time::Duration;

use cordis_ssh::{
    Connection, Endpoint, FromClient, HostIdentity, Output, PrivateKey, Server, Step, WindowSize,
};
use support::{CLIENT_KEY, CLIENT_PUBLIC_KEY, LOCKED_PUBLIC_KEY};

async fn serving(
    authorized: &[&str],
) -> (Server, tokio::sync::mpsc::UnboundedReceiver<cordis_ssh::Served>, String) {
    let identity = HostIdentity::generate().expect("a host key");
    let fingerprint = identity.fingerprint();
    let (sender, served) = tokio::sync::mpsc::unbounded_channel();
    let keys: Vec<String> = authorized.iter().map(|key| key.to_string()).collect();
    let server = Server::listen("127.0.0.1:0".parse().unwrap(), identity, &keys, sender)
        .await
        .expect("listening");
    (server, served, fingerprint)
}

async fn dial(server: &Server) -> (Connection, Arc<support::TrustAndRecord>) {
    let verifier = Arc::new(support::TrustAndRecord::new());
    let endpoint = Endpoint::new("127.0.0.1", server.address().port());
    let connection = Connection::connect(endpoint, verifier.clone(), support::client_config())
        .await
        .expect("handshake");
    (connection, verifier)
}

async fn within<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), future).await.expect("in time")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_authorized_key_gets_a_served_shell_both_ways() {
    let (server, mut served, fingerprint) = serving(&[CLIENT_PUBLIC_KEY]).await;
    let (connection, verifier) = dial(&server).await;
    let key = PrivateKey::parse(CLIENT_KEY, None).unwrap();
    let Step::Authenticated(session) = connection.private_key("me", &key, None).await.unwrap()
    else {
        panic!("the key should log in");
    };
    let seen = verifier.seen.lock().unwrap().clone();
    assert_eq!(seen[0].fingerprint, fingerprint, "the client met this host's own key");

    let mut shell =
        session.shell("xterm-256color", &[], WindowSize::new(100, 30), None).await.unwrap();
    let mut asked = within(served.recv()).await.expect("handed over");
    assert_eq!((asked.user.as_str(), asked.term.as_str()), ("me", "xterm-256color"));
    assert_eq!(asked.size, WindowSize::new(100, 30));

    shell.write(b"ls\r".to_vec()).await.unwrap();
    assert_eq!(within(asked.from_client.recv()).await, Some(FromClient::Typed(b"ls\r".to_vec())));
    shell.resize(WindowSize::new(40, 20)).await.unwrap();
    assert_eq!(
        within(asked.from_client.recv()).await,
        Some(FromClient::Resized(WindowSize::new(40, 20)))
    );

    asked.to_client.send(b"served\r\n".to_vec()).await.unwrap();
    assert_eq!(within(shell.next_output()).await, Some(Output::Stdout(b"served\r\n".to_vec())));

    shell.close().await.unwrap();
    assert_eq!(within(asked.from_client.recv()).await, Some(FromClient::Gone));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_not_named_is_refused_and_can_be_let_in_later() {
    let (server, _served, _) = serving(&[LOCKED_PUBLIC_KEY]).await;
    let key = PrivateKey::parse(CLIENT_KEY, None).unwrap();
    let (connection, _) = dial(&server).await;
    assert!(!matches!(connection.private_key("me", &key, None).await, Ok(Step::Authenticated(_))));
    let (connection, _) = dial(&server).await;
    assert!(!matches!(connection.password("me", "anything").await, Ok(Step::Authenticated(_))));

    server.authorize(&[CLIENT_PUBLIC_KEY.to_owned()]);
    let (connection, _) = dial(&server).await;
    assert!(matches!(connection.private_key("me", &key, None).await, Ok(Step::Authenticated(_))));
}

#[test]
fn a_host_identity_survives_being_written_down() {
    let identity = HostIdentity::generate().unwrap();
    let again = HostIdentity::parse(&identity.to_openssh().unwrap()).unwrap();
    assert_eq!(again.fingerprint(), identity.fingerprint());
}

/// RFC 8032's first test vector: the seed makes the key it names.
#[test]
fn a_seed_makes_its_ed25519_key() {
    let seed: [u8; 32] = [
        0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60, 0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec, 0x2c,
        0xc4, 0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19, 0x70, 0x3b, 0xac, 0x03, 0x1c, 0xae,
        0x7f, 0x60,
    ];
    let identity = HostIdentity::ed25519(&seed);
    assert_eq!(
        identity.public_key().trim(),
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINdamAGCsQq31Uv+08lkBzoO4XLz2qYjJa8CGmj3B1Ea"
    );
    let pem = identity.to_openssh().unwrap();
    assert!(PrivateKey::parse(&pem, None).is_ok(), "it logs in as an ordinary key");
}
