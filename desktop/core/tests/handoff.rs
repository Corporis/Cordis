//! Handoff end to end: a shell open here, served to another device over SSH
//! as a second window — it sees what is on the screen, and what it types
//! runs in the same shell.

use std::sync::Arc;
use std::time::Duration;

use cordis_core::Local;
use cordis_core::local_shell::Command;
use cordis_core::ssh::{
    Connection, Endpoint, HostIdentity, HostKey, HostVerifier, Output, PrivateKey, Server, Step,
    Verdict, WindowSize,
};
use cordis_desktop_core::handoff;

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
        let shell = served.recv().await.expect("a device asked");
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
