//! Settings ▸ Security's saved passwords: listed from this device's
//! keychain, and deleted. A password a host still points at is let go of
//! through the library, so it is let go of everywhere it went.

use gpui::Context;

use super::pages::{saved_password_name, security_page};
use crate::platform::{DeviceKeychain, secrets};
use crate::workspace::Desktop;

impl Desktop {
    pub(super) fn security_settings_page(&self) -> cordis_ui::Page {
        security_page(&secrets::saved(secrets::PASSWORDS), &self.hosts)
    }

    /// How the Security page names the saved password `item`.
    pub(super) fn password_name(&self, item: &str) -> String {
        let label = secrets::saved(secrets::PASSWORDS)
            .ok()
            .and_then(|saved| saved.into_iter().find(|(id, _)| id == item))
            .map(|(_, label)| label)
            .unwrap_or_default();
        saved_password_name(item, &label, &self.hosts)
    }

    /// Delete: the keychain item goes, and the host that kept it no longer does.
    pub(super) fn delete_password(&mut self, item: &str, cx: &mut Context<Self>) {
        let host = self
            .hosts
            .iter()
            .find(|host| !host.is_local() && host.password_id.eq_ignore_ascii_case(item))
            .map(|host| host.id.clone());
        let released = match (host, self.library.as_mut()) {
            (Some(host), Some(library)) => match library.edit_of(&host) {
                Some(mut edit) => {
                    edit.password = Some(String::new());
                    library.save(&edit, &DeviceKeychain).map(drop)
                }
                None => Ok(()),
            },
            _ => Ok(()),
        };
        let forgotten = released.and_then(|()| secrets::forget(secrets::PASSWORDS, item));
        self.refresh_hosts(cx);
        if let Err(error) = forgotten {
            self.settings_notice("Could Not Delete Password", &error, cx);
        }
    }
}
