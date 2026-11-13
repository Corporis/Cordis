//! Several ways to one machine: which one is taken, when the next is tried,
//! and when it is not.
//!
//! The fake host from tether-ssh stands behind two fakes of the kind a
//! network puts in the way — an edge that carries the stream as WebSocket
//! messages, and an HTTP proxy that answers `CONNECT` — all in this process,
//! on loopback, with nothing installed.

#[allow(dead_code)]
#[path = "../../tether-ssh/tests/support/mod.rs"]
mod support;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};

use tether_core::ssh::{Endpoint, RejectAll, SshError};
use tether_core::terminal::ScreenSize;
use tether_core::tunnel::{ProxyServer, Transport};
use tether_core::{Credential, Dial, DialError, Route};

/// What the edge does with a connection.
#[derive(Clone, Copy)]
enum Edge {
    /// Upgrades, and carries the stream to the host.
    Pass,
    /// Answers the upgrade with this HTTP status.
    Refuse(u16),
    /// Accepts the socket and says nothing, ever.
    Silent,
}

/// Every upgrade request an edge saw, as its headers.
type Seen = Arc<Mutex<Vec<Vec<(String, String)>>>>;

async fn edge(upstream: SocketAddr, behaviour: Edge) -> (SocketAddr, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let seen: Seen = Arc::default();
    let record = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let record = Arc::clone(&record);
            tokio::spawn(async move { carry(socket, upstream, behaviour, record).await });
        }
    });
    (address, seen)
}

// The callback's error type is tungstenite's `http::Response`, not ours.
#[allow(clippy::result_large_err)]
async fn carry(socket: TcpStream, upstream: SocketAddr, behaviour: Edge, seen: Seen) {
    if let Edge::Silent = behaviour {
        tokio::time::sleep(Duration::from_secs(60)).await;
        drop(socket);
        return;
    }
    let callback = |request: &Request, response: Response| {
        let headers = request
            .headers()
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_str().unwrap_or("").to_owned()))
            .collect();
        seen.lock().unwrap().push(headers);
        match behaviour {
            Edge::Refuse(status) => {
                let mut refusal = ErrorResponse::new(None);
                *refusal.status_mut() = status.try_into().unwrap();
                Err(refusal)
            }
            _ => Ok(response),
        }
    };
    let Ok(websocket) = tokio_tungstenite::accept_hdr_async(socket, callback).await else {
        return;
    };
    let host = TcpStream::connect(upstream).await.unwrap();
    let (mut from_host, mut to_host) = host.into_split();
    let (mut to_client, mut from_client) = websocket.split();
    let up = async {
        while let Some(Ok(message)) = from_client.next().await {
            if let Message::Binary(bytes) = message
                && to_host.write_all(&bytes).await.is_err()
            {
                break;
            }
        }
        let _ = to_host.shutdown().await;
    };
    let down = async {
        let mut buffer = vec![0u8; 16 * 1024];
        while let Ok(read) = from_host.read(&mut buffer).await {
            if read == 0
                || to_client.send(Message::Binary(buffer[..read].to_vec().into())).await.is_err()
            {
                break;
            }
        }
        let _ = to_client.close().await;
    };
    tokio::join!(up, down);
}

/// An HTTP proxy that answers `CONNECT` with `status`, and splices on 200.
/// Records each request line.
async fn proxy(status: u16) -> (ProxyServer, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let record = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let record = Arc::clone(&record);
            tokio::spawn(async move {
                let mut header = Vec::new();
                let mut byte = [0u8; 1];
                while !header.ends_with(b"\r\n\r\n") {
                    if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                        return;
                    }
                    header.push(byte[0]);
                }
                let request = String::from_utf8_lossy(&header).into_owned();
                let line = request.lines().next().unwrap_or_default().to_owned();
                record.lock().unwrap().push(line.clone());
                if status != 200 {
                    let _ =
                        socket.write_all(format!("HTTP/1.1 {status} No\r\n\r\n").as_bytes()).await;
                    return;
                }
                let target = line.split(' ').nth(1).unwrap_or_default().to_owned();
                let Ok(mut upstream) = TcpStream::connect(target).await else { return };
                let _ = socket.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await;
                let _ = tokio::io::copy_bidirectional(&mut socket, &mut upstream).await;
            });
        }
    });
    (ProxyServer::parse(&format!("http://{address}")).unwrap(), seen)
}

/// The error a dial that should have failed ended with.
fn failed(result: Result<tether_core::TerminalSession, DialError>) -> DialError {
    match result {
        Ok(_) => panic!("the dial should have failed"),
        Err(error) => error,
    }
}

/// A loopback port with nothing listening on it.
async fn dead_port() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    address
}

fn accepting_the_key() -> support::Policy {
    support::Policy { accepts_key: Some(support::CLIENT_PUBLIC_KEY), ..Default::default() }
}

fn key() -> Vec<Credential> {
    vec![Credential::PrivateKey {
        pem: support::CLIENT_KEY.to_owned(),
        passphrase: None,
        unlock: None,
    }]
}

/// The destination as a person named it — not where the bytes go.
fn named_destination() -> Endpoint {
    Endpoint::new("box.lab.internal", 22)
}

fn dial(destination: Endpoint) -> Dial {
    Dial::new(destination, support::USER)
        .verifier(Arc::new(support::TrustAndRecord::new()))
        .config(support::client_config())
        .size(ScreenSize::new(80, 24))
}

fn websocket(address: SocketAddr) -> Transport {
    Transport::websocket(&format!("ws://{address}")).unwrap()
}

#[tokio::test]
async fn a_websocket_route_carries_the_handshake_and_its_headers() {
    let (host, _) = support::listen(accepting_the_key()).await;
    let (edge, seen) = edge(host, Edge::Pass).await;
    let transport = websocket(edge).header("x-access-token", "a token").unwrap();

    let session = dial(named_destination())
        .routes(vec![Route::over(transport)])
        .connect(key())
        .await
        .expect("a session over the WebSocket");

    assert_eq!(session.route(), Some(0));
    let banner = support::BANNER.trim();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !session.screen().text().contains(banner) {
            assert!(session.changed().await, "the session ended before its banner");
        }
    })
    .await
    .expect("the shell's output crossed the WebSocket");

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(
        seen[0].contains(&("x-access-token".to_owned(), "a token".to_owned())),
        "{:?}",
        seen[0]
    );
}

#[tokio::test]
async fn an_unreachable_route_gives_way_to_the_next() {
    let (host, _) = support::listen(accepting_the_key()).await;
    let (edge, seen) = edge(host, Edge::Pass).await;
    let gone = dead_port().await;

    let session = dial(Endpoint::new(gone.ip().to_string(), gone.port()))
        .routes(vec![Route::direct(), Route::over(websocket(edge))])
        .connect(key())
        .await
        .expect("the second route");

    assert_eq!(session.route(), Some(1));
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_route_that_never_answers_gives_way_after_the_reach_timeout() {
    let (host, _) = support::listen(accepting_the_key()).await;
    let (silent, _) = edge(host, Edge::Silent).await;
    let (edge, _) = edge(host, Edge::Pass).await;

    let started = std::time::Instant::now();
    let session = dial(named_destination())
        .reach_timeout(Duration::from_millis(300))
        .routes(vec![Route::over(websocket(silent)), Route::over(websocket(edge))])
        .connect(key())
        .await
        .expect("the second route");

    assert_eq!(session.route(), Some(1));
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn a_sign_in_the_far_side_asks_for_ends_the_dial() {
    let (host, _) = support::listen(accepting_the_key()).await;
    let (gate, _) = edge(host, Edge::Refuse(403)).await;
    let (edge, after) = edge(host, Edge::Pass).await;

    let error = dial(named_destination())
        .routes(vec![Route::over(websocket(gate)), Route::over(websocket(edge))])
        .connect(key())
        .await;
    let error = failed(error);

    match error {
        DialError::Transport(error) => assert!(error.needs_authorization(), "{error}"),
        other => panic!("expected a sign-in, got {other:?}"),
    }
    assert!(after.lock().unwrap().is_empty(), "the next route was not tried");
}

#[tokio::test]
async fn a_host_key_that_is_not_trusted_ends_the_dial() {
    let (host, _) = support::listen(accepting_the_key()).await;
    let (first, _) = edge(host, Edge::Pass).await;
    let (second, after) = edge(host, Edge::Pass).await;

    let error = dial(named_destination())
        .verifier(Arc::new(RejectAll))
        .routes(vec![Route::over(websocket(first)), Route::over(websocket(second))])
        .connect(key())
        .await;
    let error = failed(error);

    assert!(matches!(error, DialError::Ssh(SshError::HostRejected { .. })), "{error:?}");
    assert!(after.lock().unwrap().is_empty(), "the next route was not tried");
}

#[tokio::test]
async fn a_refused_login_ends_the_dial() {
    let (host, observed) = support::listen(support::Policy::default()).await;
    let (first, _) = edge(host, Edge::Pass).await;
    let (second, after) = edge(host, Edge::Pass).await;

    let error = dial(named_destination())
        .routes(vec![Route::over(websocket(first)), Route::over(websocket(second))])
        .connect(key())
        .await;
    let error = failed(error);

    assert!(matches!(error, DialError::Refused { .. }), "{error:?}");
    assert!(after.lock().unwrap().is_empty(), "the next route was not tried");
    assert_eq!(observed.lock().unwrap().public_key_attempts, 0, "the key was only offered");
}

#[tokio::test]
async fn when_every_route_is_unreachable_each_is_named() {
    let first = dead_port().await;
    let second = dead_port().await;

    let error = dial(named_destination())
        .routes(vec![
            Route::over(Transport::tcp(first.ip().to_string(), first.port())),
            Route::over(websocket(second)),
        ])
        .connect(key())
        .await;
    let error = failed(error);

    let DialError::Ssh(SshError::Unreachable { endpoint, cause }) = error else {
        panic!("expected unreachable, got {error:?}");
    };
    assert_eq!(endpoint, "box.lab.internal:22");
    assert!(cause.contains(&first.to_string()), "{cause}");
    assert!(cause.contains(&format!("ws://{second}")), "{cause}");
}

#[tokio::test]
async fn a_websocket_goes_through_an_http_proxy() {
    let (host, _) = support::listen(accepting_the_key()).await;
    let (edge, seen) = edge(host, Edge::Pass).await;
    let (proxy, requests) = proxy(200).await;

    let session = dial(named_destination())
        .routes(vec![Route::over(websocket(edge).proxy(Some(proxy)))])
        .connect(key())
        .await
        .expect("a session through the proxy");

    assert_eq!(session.route(), Some(0));
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(*requests.lock().unwrap(), vec![format!("CONNECT {edge} HTTP/1.1")]);
}

#[tokio::test]
async fn ssh_itself_goes_through_an_http_proxy() {
    let (host, _) = support::listen(accepting_the_key()).await;
    let (proxy, requests) = proxy(200).await;

    let session = dial(named_destination())
        .routes(vec![Route::over(
            Transport::tcp(host.ip().to_string(), host.port()).proxy(Some(proxy)),
        )])
        .connect(key())
        .await
        .expect("a session through the proxy");

    assert_eq!(session.route(), Some(0));
    assert_eq!(*requests.lock().unwrap(), vec![format!("CONNECT {host} HTTP/1.1")]);
}

#[tokio::test]
async fn a_proxy_that_wants_credentials_is_unreachable_and_says_why() {
    let (host, _) = support::listen(accepting_the_key()).await;
    let (proxy, _) = proxy(407).await;

    let error = dial(named_destination())
        .routes(vec![Route::over(
            Transport::tcp(host.ip().to_string(), host.port()).proxy(Some(proxy)),
        )])
        .connect(key())
        .await;
    let error = failed(error);

    let DialError::Ssh(SshError::Unreachable { cause, .. }) = error else {
        panic!("expected unreachable, got {error:?}");
    };
    assert!(cause.contains("407"), "{cause}");
}

#[tokio::test]
async fn a_direct_dial_still_reaches_its_own_address() {
    let (host, _) = support::listen(accepting_the_key()).await;
    let session = dial(Endpoint::new(host.ip().to_string(), host.port()))
        .connect(key())
        .await
        .expect("a direct session");
    assert_eq!(session.route(), Some(0));
}
