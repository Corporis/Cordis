//! A server that will not have this connection says why — before the
//! handshake, as `sshd` does when it is busy or closed to logins, or in its
//! goodbye after too many attempts — and the failure carries its words.

#[allow(dead_code)]
mod support;

use std::sync::Arc;

use support::{PASSWORD, Policy, USER};
use tether_ssh::{Connection, Endpoint, SshError, Step};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

fn endpoint(port: u16) -> Endpoint {
    Endpoint::new("127.0.0.1", port)
}

/// A listener that answers each connection with `notice`, then closes.
async fn closing_with(notice: &'static [u8]) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let _ = socket.write_all(notice).await;
            let _ = socket.shutdown().await;
        }
    });
    port
}

async fn connect(port: u16) -> Result<Connection, SshError> {
    Connection::connect(
        endpoint(port),
        Arc::new(support::TrustAndRecord::new()),
        support::client_config(),
    )
    .await
}

#[tokio::test]
async fn a_notice_before_the_handshake_is_the_reason_given() {
    let port = closing_with(
        b"Access to the system has been closed for security reasons. For more information see:\r\n\
          https://example.org/service-breaks/\r\n\r\n",
    )
    .await;
    let error = connect(port).await.expect_err("the server turned it away");
    let SshError::TurnedAway { said: Some(said), .. } = &error else {
        panic!("{error:?}");
    };
    assert!(said.starts_with("Access to the system has been closed"), "{said}");
    assert!(said.ends_with("https://example.org/service-breaks/"), "{said}");
}

#[tokio::test]
async fn a_busy_server_is_turned_away_too() {
    let port = closing_with(b"Exceeded MaxStartups\r\n").await;
    let error = connect(port).await.expect_err("busy");
    assert!(
        matches!(&error, SshError::TurnedAway { said: Some(said), .. } if said == "Exceeded MaxStartups"),
        "{error:?}"
    );
}

#[tokio::test]
async fn closing_without_a_word_is_turned_away_with_nothing_said() {
    let port = closing_with(b"").await;
    let error = connect(port).await.expect_err("closed");
    assert!(matches!(error, SshError::TurnedAway { said: None, .. }), "{error:?}");
}

#[tokio::test]
async fn a_goodbye_after_too_many_attempts_is_said_in_the_server_s_words() {
    let (stream, _) = support::start(Policy { auth_attempts: 1, ..Policy::default() });
    let connection = Connection::connect_over(
        endpoint(22),
        stream,
        Arc::new(support::TrustAndRecord::new()),
        support::client_config(),
    )
    .await
    .expect("handshake");
    let Step::Rejected { retry, .. } = connection.password(USER, PASSWORD).await.unwrap() else {
        panic!("the fake host refuses passwords");
    };
    let error = retry.password(USER, PASSWORD).await.expect_err("one attempt too many");
    let SshError::Disconnected { cause } = &error else { panic!("{error:?}") };
    assert!(cause.contains("Too many authentication attempts"), "{cause}");
}
