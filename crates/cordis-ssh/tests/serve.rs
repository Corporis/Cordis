//! This machine as a host: a client with an authorized key gets a shell the
//! caller serves, both ways, and its commands, subsystems and ports are the
//! caller's to relay; a key not named, or a password, gets nothing.

#[allow(dead_code)] // the fake host and its scripts are other tests'; this one needs the keys
mod support;

use std::sync::Arc;
use std::time::Duration;

use cordis_ssh::{
    Asked, Connection, Endpoint, FromClient, HostIdentity, Output, PrivateKey, Relayed, Request,
    Served, Server, Session, Step, WindowSize,
};
use support::{CLIENT_KEY, CLIENT_PUBLIC_KEY, LOCKED_PUBLIC_KEY};

async fn serving(
    authorized: &[&str],
) -> (Server, tokio::sync::mpsc::UnboundedReceiver<Request>, String) {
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

async fn logged_in(server: &Server) -> Session {
    let (connection, _) = dial(server).await;
    let key = PrivateKey::parse(CLIENT_KEY, None).unwrap();
    let Ok(Step::Authenticated(session)) = connection.private_key("me", &key, None).await else {
        panic!("the key should log in");
    };
    session
}

async fn shell_asked(requests: &mut tokio::sync::mpsc::UnboundedReceiver<Request>) -> Served {
    match within(requests.recv()).await {
        Some(Request::Shell(served)) => served,
        other => panic!("a shell, not {other:?}"),
    }
}

async fn relay_asked(requests: &mut tokio::sync::mpsc::UnboundedReceiver<Request>) -> Relayed {
    match within(requests.recv()).await {
        Some(Request::Relay(relayed)) => relayed,
        other => panic!("a relay, not {other:?}"),
    }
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
    let mut asked = shell_asked(&mut served).await;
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
    assert_eq!(within(asked.from_client.recv()).await, Some(FromClient::Ended));
    assert_eq!(within(asked.from_client.recv()).await, Some(FromClient::Gone));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_carries_what_its_client_asked_to_have_set() {
    let (server, mut requests, _) = serving(&[CLIENT_PUBLIC_KEY]).await;
    let session = logged_in(&server).await;
    let named = ("CORDIS_TERMINAL".to_owned(), "/dev/ttys004".to_owned());
    let long = ("LONG".to_owned(), "x".repeat(4096));
    let _shell = session
        .shell("xterm", &[long, named.clone()], WindowSize::new(80, 24), None)
        .await
        .unwrap();
    assert_eq!(shell_asked(&mut requests).await.environment, [named], "and nothing oversized");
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

#[tokio::test(flavor = "multi_thread")]
async fn a_command_is_relayed_and_answered_as_it_ended() {
    let (server, mut requests, _) = serving(&[CLIENT_PUBLIC_KEY]).await;
    let session = logged_in(&server).await;
    let _shell = session.shell("xterm", &[], WindowSize::new(80, 24), None).await.unwrap();
    let shell = shell_asked(&mut requests).await;

    let mut command = session.exec("tmux list-sessions").await.unwrap();
    let relayed = relay_asked(&mut requests).await;
    assert_eq!(relayed.asked, Asked::Command("tmux list-sessions".into()));
    assert_eq!(relayed.client, shell.client, "the relay names the shell's connection");
    relayed.to_client.send(b"main".to_vec()).await.unwrap();
    relayed.to_client.complain(b"warning".to_vec()).await.unwrap();
    relayed.to_client.end(3).await;
    let mut heard = Vec::new();
    while let Some(output) = within(command.next_output()).await {
        heard.push(output);
    }
    assert_eq!(
        heard,
        [Output::Stdout(b"main".to_vec()), Output::Stderr(b"warning".to_vec()), Output::Exited(3),]
    );

    // Another connection is another client.
    let other = logged_in(&server).await;
    let _command = other.exec("true").await.unwrap();
    assert_ne!(relay_asked(&mut requests).await.client, shell.client);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subsystem_and_a_port_are_relayed_both_ways() {
    let (server, mut requests, _) = serving(&[CLIENT_PUBLIC_KEY]).await;
    let session = logged_in(&server).await;

    let mut sftp = session.subsystem("sftp").await.unwrap();
    let mut relayed = relay_asked(&mut requests).await;
    assert_eq!(relayed.asked, Asked::Subsystem("sftp".into()));
    sftp.write(b"hello".to_vec()).await.unwrap();
    assert_eq!(
        within(relayed.from_client.recv()).await,
        Some(FromClient::Typed(b"hello".to_vec()))
    );
    relayed.to_client.send(b"back".to_vec()).await.unwrap();
    assert_eq!(within(sftp.next_output()).await, Some(Output::Stdout(b"back".to_vec())));
    sftp.close().await.unwrap();
    let ended = within(relayed.from_client.recv()).await;
    assert!(matches!(ended, Some(FromClient::Ended | FromClient::Gone)), "{ended:?}");

    let mut port = session.direct_tcpip("127.0.0.1", 8888).await.unwrap();
    let mut relayed = relay_asked(&mut requests).await;
    assert_eq!(relayed.asked, Asked::Port { host: "127.0.0.1".into(), port: 8888 });
    port.write(b"GET /".to_vec()).await.unwrap();
    assert_eq!(
        within(relayed.from_client.recv()).await,
        Some(FromClient::Typed(b"GET /".to_vec()))
    );
    relayed.to_client.send(b"200".to_vec()).await.unwrap();
    assert_eq!(within(port.next_output()).await, Some(Output::Stdout(b"200".to_vec())));
    relayed.to_client.close().await;
    assert_eq!(within(port.next_output()).await, None, "closed from this side");
}
