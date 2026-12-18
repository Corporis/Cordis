//! Handoff end to end: a shell open here, served to another device over SSH
//! as a second window — it sees what is on the screen, and what it types
//! runs in the same shell; what its plugins run beside the shell runs where
//! that shell is.

use std::sync::Arc;
use std::time::Duration;

use cordis_core::Local;
use cordis_core::local_shell::Command;
use cordis_core::ssh::{
    Connection, Endpoint, HostIdentity, HostKey, HostVerifier, Output, PrivateKey, Request, Server,
    Session, Step, Verdict, WindowSize,
};
use cordis_desktop_core::{handoff, handoff_relay};

struct Trusting;

#[async_trait::async_trait]
impl HostVerifier for Trusting {
    async fn verify(&self, _: &Endpoint, _: &HostKey) -> Verdict {
        Verdict::Trusted
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_device_types_into_the_shell_open_here() {
    #[cfg(windows)]
    let (command, here, there) =
        (Command::new("cmd.exe").arg("/D").arg("/Q"), "echo here-2^1\r", "echo there-4^2\r");
    #[cfg(not(windows))]
    let (command, here, there) =
        (Command::new("/bin/sh"), "PS1='$ '; echo here-$((20+1))\r", "echo there-$((40+2))\r");
    let session = Local::running(command).open().await.expect("a shell here");
    session.write(here.as_bytes().to_vec()).unwrap();

    // The key the Mac made when it started serving, which the phone has
    // from the offer.
    let login = handoff::LoginKey::generate().unwrap();
    let device_key = PrivateKey::parse(&login.openssh().unwrap(), None).unwrap();
    let (sender, mut served) = tokio::sync::mpsc::unbounded_channel();
    let server = Server::listen(
        "127.0.0.1:0".parse().unwrap(),
        HostIdentity::generate().unwrap(),
        &[login.authorized_key()],
        sender,
    )
    .await
    .unwrap();
    let share = session.share();
    tokio::spawn(async move {
        let Some(Request::Shell(shell)) = served.recv().await else { panic!("a shell") };
        handoff::attach(share, shell).await;
    });

    let endpoint = Endpoint::new("127.0.0.1", server.address().port());
    let config = Arc::new(cordis_core::ssh::Config::default());
    let connection = Connection::connect(endpoint, Arc::new(Trusting), config).await.unwrap();
    let Step::Authenticated(remote) =
        connection.private_key("me", &device_key, None).await.unwrap()
    else {
        panic!("the device's key logs in");
    };
    let mut shell =
        remote.shell("xterm-256color", &[], WindowSize::new(60, 20), None).await.unwrap();
    shell.write(there.as_bytes().to_vec()).await.unwrap();

    let mut seen = Vec::new();
    let heard = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(Output::Stdout(bytes)) = shell.next_output().await {
            seen.extend_from_slice(&bytes);
            let text = String::from_utf8_lossy(&seen);
            if text.contains("there-42") {
                return text.contains("here-21");
            }
        }
        false
    })
    .await;
    assert_eq!(heard, Ok(true), "{}", String::from_utf8_lossy(&seen));
    assert_eq!(session.size().columns, 60, "the device's size is the terminal's now");
}

/// A device logged in to a server whose every relay runs on `connection`.
async fn relaying(connection: Option<cordis_core::Connection>) -> (Server, Session) {
    let login = handoff::LoginKey::generate().unwrap();
    let device_key = PrivateKey::parse(&login.openssh().unwrap(), None).unwrap();
    let (sender, mut requests) = tokio::sync::mpsc::unbounded_channel();
    let server = Server::listen(
        "127.0.0.1:0".parse().unwrap(),
        HostIdentity::generate().unwrap(),
        &[login.authorized_key()],
        sender,
    )
    .await
    .unwrap();
    tokio::spawn(async move {
        while let Some(request) = requests.recv().await {
            if let Request::Relay(relayed) = request {
                tokio::spawn(handoff_relay::relay(connection.clone(), relayed));
            }
        }
    });
    let endpoint = Endpoint::new("127.0.0.1", server.address().port());
    let config = Arc::new(cordis_core::ssh::Config::default());
    let connection = Connection::connect(endpoint, Arc::new(Trusting), config).await.unwrap();
    let Ok(Step::Authenticated(session)) = connection.private_key("me", &device_key, None).await
    else {
        panic!("the device's key logs in");
    };
    (server, session)
}

async fn everything(shell: &mut cordis_core::ssh::Shell) -> (Vec<u8>, Vec<u8>, Option<u32>) {
    let (mut out, mut err, mut status) = (Vec::new(), Vec::new(), None);
    let heard = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(output) = shell.next_output().await {
            match output {
                Output::Stdout(bytes) => out.extend(bytes),
                Output::Stderr(bytes) => err.extend(bytes),
                Output::Exited(code) => status = Some(code),
            }
        }
    })
    .await;
    assert!(heard.is_ok(), "the relay ended");
    (out, err, status)
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_runs_where_the_terminal_is_and_answers_as_it_ended() {
    let here = Local::running(Command::new("/bin/sh")).open().await.expect("a shell here");
    let (_server, device) = relaying(here.connection()).await;

    let mut command = device.exec("echo relayed-$((40+2)); echo said >&2; exit 3").await.unwrap();
    let (out, err, status) = everything(&mut command).await;
    assert_eq!(String::from_utf8_lossy(&out), "relayed-42\n");
    assert_eq!(String::from_utf8_lossy(&err), "said\n");
    assert_eq!(status, Some(3));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_with_nothing_beside_its_shell_refuses_at_once() {
    let (_server, device) = relaying(None).await;
    let mut command = device.exec("true").await.unwrap();
    let (out, _, status) = everything(&mut command).await;
    assert!(out.is_empty());
    assert_eq!(status, Some(255));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_port_is_reached_where_the_terminal_is() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut asked = [0u8; 4];
        socket.read_exact(&mut asked).await.unwrap();
        socket.write_all(b"pong").await.unwrap();
    });
    let here = Local::running(Command::new("/bin/sh")).open().await.expect("a shell here");
    let (_server, device) = relaying(here.connection()).await;

    let mut tunnel = device.direct_tcpip("127.0.0.1", port).await.unwrap();
    tunnel.write(b"ping".to_vec()).await.unwrap();
    let (out, _, _) = everything(&mut tunnel).await;
    assert_eq!(out, b"pong");

    let elsewhere = device.direct_tcpip("192.0.2.1", 80).await.unwrap();
    let mut elsewhere = elsewhere;
    let (out, _, _) = everything(&mut elsewhere).await;
    assert!(out.is_empty(), "only the terminal's own loopback is reached");
}
