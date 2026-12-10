//! A link asked whether it still reaches the far side, and ended when it
//! does not: the built-in client against the in-process server. The
//! OpenSSH side, whose dead link is a script, is `ssh_master.rs`.

#[allow(dead_code)]
#[path = "../../cordis-ssh/tests/support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::Duration;

use cordis_core::ssh::Endpoint;
use cordis_core::terminal::ScreenSize;
use cordis_core::{Credential, Dial, Ending, TerminalSession};

async fn logged_in() -> TerminalSession {
    let (address, _) = support::listen(support::Policy {
        accepts_key: Some(support::CLIENT_PUBLIC_KEY),
        ..support::Policy::default()
    })
    .await;
    Dial::new(Endpoint::new(address.ip().to_string(), address.port()), support::USER)
        .verifier(Arc::new(support::TrustAndRecord::new()))
        .config(support::client_config())
        .size(ScreenSize::new(80, 24))
        .connect(vec![Credential::PrivateKey {
            pem: support::CLIENT_KEY.to_owned(),
            passphrase: None,
            unlock: None,
            certificate: None,
        }])
        .await
        .expect("the test key logs in")
}

/// A server that is there answers the round trip, whatever it makes of
/// the port asked for.
#[tokio::test]
async fn a_live_link_answers() {
    let session = logged_in().await;
    let lease = session.connection().expect("a lease");
    let answered = tokio::time::timeout(Duration::from_secs(10), lease.answers()).await;
    assert_eq!(answered, Ok(true));
}

/// Severed, the link takes its terminals with it, and they end as lost —
/// what asks for a reconnect — not as a shell that exited.
#[tokio::test]
async fn a_severed_link_ends_its_terminals_as_lost() {
    let session = logged_in().await;
    let lease = session.connection().expect("a lease");

    lease.sever().await;

    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        while session.ending().is_none() {
            session.changed().await;
        }
    })
    .await;
    assert!(ended.is_ok(), "the terminal outlived its link");
    assert!(matches!(session.ending(), Some(Ending::Lost(_))), "{:?}", session.ending());
}
