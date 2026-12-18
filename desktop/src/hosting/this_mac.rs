//! This Mac let in with a key of its own (Decisions/0039). A Mac's `sshd`
//! takes the account's password the first time; once it has, the key is
//! made, put in the account's `authorized_keys` over that very login —
//! let in from loopback only — and kept in this device's keychain, and
//! the next login uses it. The password is never kept: This Mac is not a
//! library host, and a key the person can see in their own file is
//! clearer than a second copy of their Mac's password.

use std::sync::Arc;

use cordis_core::TerminalSession;
use cordis_desktop_core::hosts::{THIS_MAC_ID, THIS_MAC_KEY};
use cordis_desktop_core::library::{authorization, keygen};
use cordis_desktop_core::login;
use cordis_desktop_core::split::PaneId;
use gpui::Context;

use crate::platform::secrets;
use crate::workspace::Desktop;

impl Desktop {
    /// After a password let This Mac's terminal `id` in: whether to use a
    /// key from now on. Not Now holds for the run.
    pub(super) fn offer_this_mac_key(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if self.kept_declined.contains(THIS_MAC_ID) {
            return;
        }
        let Some(session) = self.terminals.live(id).map(|live| Arc::clone(&live.session)) else {
            return;
        };
        let asker = self.asker(None);
        let runtime = Arc::clone(&self.runtime);
        cx.spawn(async move |this, cx| {
            if asker.ask(login::this_mac_key()).await.is_none() {
                let _ = this.update(cx, |this, _| this.kept_declined.insert(THIS_MAC_ID.into()));
                return;
            }
            let installed = runtime
                .spawn(install(session))
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            match installed {
                Ok(()) => {
                    let _ = this.update(cx, |this, cx| this.refresh_hosts(cx));
                }
                Err(error) => {
                    eprintln!("cordis-desktop: This Mac's key: {error}");
                    let notice = cordis_desktop_core::dialog::Dialog::notice(
                        "Could Not Set Up a Key for This Mac",
                        &error,
                    );
                    let _ = asker.ask(notice).await;
                }
            }
        })
        .detach();
    }
}

/// The key made, let in over `session`'s login, then kept. Kept last: a
/// line written for a key that was not kept is replaced by the next.
async fn install(session: Arc<TerminalSession>) -> Result<(), String> {
    let key = keygen::generate(THIS_MAC_KEY)?;
    let script = authorization::this_mac_script(&key.public)?;
    let connection = session.connection().ok_or("This Mac is no longer connected.")?;
    let output = connection.execute(&script).await.map_err(|error| error.to_string())?;
    if output.status != Some(0) {
        return Err(authorization::failure(output.status));
    }
    secrets::write(secrets::CREDENTIALS, THIS_MAC_KEY, "This Mac", &key.private_pem)
}
