//! What another device asks of a continued terminal besides its shell: a
//! command, the `sftp` subsystem, a port. Its plugins ask these of their
//! lease as they would of any host's, and the lease is this Mac's server;
//! here each is run where the served terminal's own shell is — its
//! [`Connection`] — so a plugin on the phone sees the machine the terminal
//! is on, not this Mac. Nothing reaches this Mac's own shell:
//! a terminal with no connection, another subsystem, a host that is not
//! loopback there — each is ended at once.

use std::time::Duration;

use cordis_core::Connection;
use cordis_core::ssh::{Asked, FromClient, Relayed, ToClient};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc::UnboundedReceiver;

/// The longest a relayed command runs. The device bounds its own wait
/// more tightly; this only ends one whose device never closed it.
const COMMAND_LIMIT: Duration = Duration::from_secs(600);

/// How a relay that ran nothing ends: as a command that failed would.
const REFUSED: u32 = 255;

/// Bytes read at a time from a forwarded port.
const CHUNK: usize = 16 * 1024;

/// Runs `relayed` on `connection`, the served terminal's, until it or the
/// device is done; ends it at once when there is nothing to run it on.
pub async fn relay(connection: Option<Connection>, relayed: Relayed) {
    let Relayed { asked, from_client, to_client, .. } = relayed;
    let Some(connection) = connection else {
        return refuse(&to_client, &asked, "this terminal runs nothing beside its shell").await;
    };
    match asked {
        Asked::Command(command) => run(&connection, &command, from_client, &to_client).await,
        Asked::Subsystem(name) if name == "sftp" => match connection.sftp().await {
            Ok(channel) => pump(channel, from_client, &to_client).await,
            Err(error) => {
                let _ = to_client.complain(error.to_string().into_bytes()).await;
                to_client.end(REFUSED).await;
            }
        },
        Asked::Port { host, port } if loopback(&host) => {
            carry(&connection, port, from_client, &to_client).await;
        }
        asked => refuse(&to_client, &asked, "not relayed").await,
    }
}

async fn refuse(to_client: &ToClient, asked: &Asked, why: &str) {
    match asked {
        Asked::Port { .. } => to_client.close().await,
        Asked::Command(_) | Asked::Subsystem(_) => {
            let _ = to_client.complain(format!("{why}\n").into_bytes()).await;
            to_client.end(REFUSED).await;
        }
    }
}

/// The far side's own loopback, as the device's forwards ask for it.
fn loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "::1" | "localhost")
}

/// The command's answer, sent back as it ended; dropped unanswered when
/// the device stops waiting.
async fn run(
    connection: &Connection,
    command: &str,
    mut from_client: UnboundedReceiver<FromClient>,
    to_client: &ToClient,
) {
    let ran = tokio::select! {
        ran = connection.execute_within(command, COMMAND_LIMIT) => ran,
        () = gone(&mut from_client) => return,
    };
    match ran {
        Ok(capture) => {
            if !capture.stdout.is_empty() && to_client.send(capture.stdout).await.is_err() {
                return;
            }
            if !capture.stderr.is_empty() {
                let _ = to_client.complain(capture.stderr).await;
            }
            let status = capture.status.and_then(|status| u32::try_from(status).ok());
            to_client.end(status.unwrap_or(REFUSED)).await;
        }
        Err(error) => {
            let _ = to_client.complain(format!("{error}\n").into_bytes()).await;
            to_client.end(REFUSED).await;
        }
    }
}

/// Until the device closes the channel or goes; what it sends meanwhile
/// is not wanted.
async fn gone(from_client: &mut UnboundedReceiver<FromClient>) {
    while let Some(message) = from_client.recv().await {
        if message == FromClient::Gone {
            return;
        }
    }
}

/// The subsystem's bytes both ways, until either side ends.
async fn pump(
    mut channel: cordis_core::Channel,
    mut from_client: UnboundedReceiver<FromClient>,
    to_client: &ToClient,
) {
    loop {
        tokio::select! {
            read = channel.read() => match read {
                Ok(Some(bytes)) => {
                    if to_client.send(bytes).await.is_err() {
                        break;
                    }
                }
                Ok(None) => {
                    to_client.end(0).await;
                    break;
                }
                Err(error) => {
                    let _ = to_client.complain(error.to_string().into_bytes()).await;
                    to_client.end(REFUSED).await;
                    break;
                }
            },
            message = from_client.recv() => match message {
                Some(FromClient::Typed(bytes)) => {
                    if channel.write(&bytes).await.is_err() {
                        to_client.end(REFUSED).await;
                        break;
                    }
                }
                Some(FromClient::Resized(_)) => {}
                Some(FromClient::Ended | FromClient::Gone) | None => {
                    to_client.end(0).await;
                    break;
                }
            },
        }
    }
    channel.close().await;
}

/// One forwarded connection to `port` on the terminal's machine.
async fn carry(
    connection: &Connection,
    port: u16,
    mut from_client: UnboundedReceiver<FromClient>,
    to_client: &ToClient,
) {
    let (near, far) = tokio::io::duplex(CHUNK * 4);
    let connection = connection.clone();
    let carried = tokio::spawn(async move { connection.carry(port, far).await });
    let (mut near_read, mut near_write) = tokio::io::split(near);
    let mut buffer = vec![0u8; CHUNK];
    loop {
        tokio::select! {
            read = near_read.read(&mut buffer) => match read {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if to_client.send(buffer[..n].to_vec()).await.is_err() {
                        break;
                    }
                }
            },
            message = from_client.recv() => match message {
                Some(FromClient::Typed(bytes)) => {
                    if near_write.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                Some(FromClient::Resized(_)) => {}
                Some(FromClient::Ended) => {
                    let _ = near_write.shutdown().await;
                }
                Some(FromClient::Gone) | None => break,
            },
        }
    }
    carried.abort();
    to_client.close().await;
}
