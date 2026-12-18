//! Remote Login for This Mac (`Host::this_mac`): a sandboxed Mac app cannot
//! start a shell that runs the person's own tools, so This Mac is an SSH
//! login to the Mac's own `sshd`, which only System Settings turns on.
//!
//! A dial to This Mac first knocks on port 22. Nothing there is not a
//! failure to report but a step to take: the question says why, Open
//! Settings opens Sharing with Remote Login's sheet up, and the login waits
//! for the port to answer and dials again by itself. Not Now ends quietly.

use std::time::Duration;

use cordis_desktop_core::login;

use crate::connect::Asker;
use crate::platform;

/// The port Remote Login's `sshd` answers on.
const SSH: (&str, u16) = ("127.0.0.1", 22);
/// How long a knock waits for an answer on this machine.
const KNOCK: Duration = Duration::from_secs(1);
/// How often, and for how long, the port is tried after Settings opened.
const POLL: Duration = Duration::from_secs(1);
const PATIENCE: Duration = Duration::from_secs(10 * 60);

/// Whether something answers on this Mac's SSH port.
pub(crate) async fn on() -> bool {
    matches!(tokio::time::timeout(KNOCK, tokio::net::TcpStream::connect(SSH)).await, Ok(Ok(_)))
}

/// Asks, opens Remote Login's settings, and waits for it to be turned on.
/// `true` when it is: dial again. A no, or a wait that ran out, is `false`.
pub(crate) async fn guide(asker: &Asker) -> bool {
    if asker.ask(login::remote_login()).await.is_none() {
        return false;
    }
    if !platform::open_external(login::REMOTE_LOGIN_SETTINGS) {
        return false;
    }
    asker
        .runtime
        .spawn(async {
            let deadline = tokio::time::Instant::now() + PATIENCE;
            while tokio::time::Instant::now() < deadline {
                if on().await {
                    return true;
                }
                tokio::time::sleep(POLL).await;
            }
            false
        })
        .await
        .unwrap_or(false)
}
