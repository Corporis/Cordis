//! What a host's page under Settings ▸ Identities does: a key made, its
//! public half copied, a one-time-code seed kept, the device that answers
//! for codes chosen, a conflict settled, and a key put on the server or
//! taken off it.

use cordis_desktop_core::library::Library;
use cordis_desktop_core::library::authorization::{self, Authorization, INSTALLED_HERE, PREPARED};
use cordis_desktop_core::settings::Page as Route_;
use cordis_desktop_core::totp::Totp;
use gpui::{ClipboardItem, Context};

use crate::platform::DeviceKeychain;
use crate::workspace::Desktop;

/// What a host's page holds that is not saved yet.
#[derive(Default)]
pub(crate) struct HostForm {
    pub(super) seed: String,
    pub(super) device: String,
    pub(super) public_key: String,
    /// A key is being put on, or taken off, the server.
    pub(super) applying: bool,
    /// Part of the page's key: bumped to start its fields over.
    pub(super) serial: u64,
}

const NOT_A_SEED: &str = "That isn’t a two-factor secret or an otpauth:// link.";
const NOT_CONNECTED: &str = "Open a terminal on this host first, then install.";
const NOT_CONNECTED_REVOKE: &str = "Open a terminal on this host to finish removing the key.";

impl Desktop {
    /// The host whose page is shown, if one is.
    pub(super) fn shown_host(&self) -> Option<String> {
        match self.settings.as_ref()?.route.top()? {
            Route_::Host(id) | Route_::Authorize(id) => Some(id.clone()),
            _ => None,
        }
    }

    fn host_form(&mut self) -> Option<&mut HostForm> {
        self.settings.as_mut().map(|settings| &mut settings.host_form)
    }

    /// A field on a host's page. `true` when it was one.
    pub(super) fn edit_host_form(&mut self, field: &str, text: String) -> bool {
        if self.shown_host().is_none() {
            return false;
        }
        let Some(form) = self.host_form() else { return false };
        match field {
            "otp-seed" => form.seed = text,
            "auth-device" => form.device = text,
            "auth-key" => form.public_key = text,
            _ => return false,
        }
        true
    }

    /// A button on a host's page, or Create SSH Keys on the list. `None`
    /// when `id` is not one of theirs; otherwise whether to draw again.
    pub(super) fn identity_button(&mut self, id: &str, cx: &mut Context<Self>) -> Option<bool> {
        if id == "keys-create-all" {
            self.create_missing_keys(cx);
            return Some(true);
        }
        let host = self.shown_host()?;
        // What the page holds is saved before the library changes under it.
        self.flush_draft(cx);
        match id {
            "create-key" => self.change_library(cx, |library| {
                library.generate_key(&host, &DeviceKeychain).map(drop)
            }),
            "copy-public-key" => self.copy_public_key(&host, cx),
            "otp-save" => self.save_seed(&host, cx),
            "resolve-local" | "resolve-remote" => self.change_library(cx, |library| {
                library.resolve(&host, id == "resolve-remote", &DeviceKeychain)
            }),
            "auth-prepare" => self.prepare_authorization(&host, cx),
            "auth-install" => self.install_authorization(&host, cx),
            "auth-this-device" => self.install_device_key(&host, cx),
            _ => return self.authorization_button(&host, id, cx),
        }
        Some(true)
    }

    fn authorization_button(
        &mut self,
        host: &str,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let (verb, record) = id.split_once(':')?;
        let found =
            self.library.as_ref()?.authorizations(host).into_iter().find(|a| a.id == record);
        match (verb, found) {
            ("auth-copy", Some(found)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(found.public_key));
            }
            ("auth-revoke", Some(found)) => self.revoke_authorization(found, cx),
            _ => return None,
        }
        Some(true)
    }

    /// Runs one change on the library, then lists the hosts again; what
    /// it could not do is said in a dialog naming the host it was for.
    pub(super) fn change_library(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Library) -> Result<(), String>,
    ) {
        let changed = match self.library.as_mut() {
            Some(library) => change(library),
            None => Err(crate::host_library::UNAVAILABLE.into()),
        };
        if let Err(error) = changed {
            let name = self.shown_host().and_then(|id| {
                self.hosts.iter().find(|host| host.id == id).map(|host| host.display_name())
            });
            let title = format!("Could Not Change {}", name.as_deref().unwrap_or("Host"));
            self.settings_notice(&title, &error, cx);
        }
        self.refresh_hosts(cx);
    }

    /// `SyncSettings`' Create SSH Keys: one for each host without.
    fn create_missing_keys(&mut self, cx: &mut Context<Self>) {
        let missing = self.library.as_ref().map(Library::keyless_hosts).unwrap_or_default();
        self.change_library(cx, |library| {
            let failures: Vec<String> = missing
                .iter()
                .filter_map(|host| {
                    let made = library.generate_key(&host.id, &DeviceKeychain);
                    made.err().map(|error| format!("{}: {error}", host.display_name()))
                })
                .collect();
            if failures.is_empty() { Ok(()) } else { Err(failures.join("\n")) }
        });
    }

    fn copy_public_key(&mut self, host: &str, cx: &mut Context<Self>) {
        if let Some(public) = self.library.as_ref().and_then(|library| library.public_key(host)) {
            cx.write_to_clipboard(ClipboardItem::new_string(public));
        }
    }

    /// Save Secret: the seed is checked, kept, and the field emptied.
    fn save_seed(&mut self, host: &str, cx: &mut Context<Self>) {
        let Some(form) = self.host_form() else { return };
        let seed = std::mem::take(&mut form.seed);
        form.serial += 1;
        if seed.trim().is_empty() {
            return;
        }
        self.change_library(cx, |library| {
            let otp = Totp::importing(&seed).ok_or(NOT_A_SEED)?;
            library.set_otp(host, &otp.stored_text(), &DeviceKeychain)
        });
    }

    /// The MFA Device picker: this device, or one of those paired.
    pub(super) fn pick_approval_device(&mut self, cx: &mut Context<Self>) {
        let (Some(host), Some(library)) = (self.shown_host(), self.library.as_ref()) else {
            return;
        };
        let current = library.approval_device(&host);
        let devices: Vec<(Option<String>, String)> = std::iter::once((None, "This Device".into()))
            .chain(library.trusted_devices().into_iter().map(|(id, name)| (Some(id), name)))
            .collect();
        let entries = devices.iter().map(|(id, name)| (name.clone(), *id == current)).collect();
        self.pick_from_menu("mfa-device", entries, cx, move |this, chosen, cx| {
            let Some((device, _)) = devices.get(chosen) else { return };
            this.change_library(cx, |library| {
                library.set_approval_device(&host, device.as_deref(), &DeviceKeychain)
            });
            this.show_settings(cx);
        });
    }

    /// The device name and key typed, checked; `None` says why not.
    fn typed_authorization(&mut self, cx: &mut Context<Self>) -> Option<(String, String)> {
        let form = self.host_form()?;
        let (device, typed) = (form.device.trim().to_owned(), form.public_key.clone());
        if device.is_empty() || typed.trim().is_empty() {
            return None;
        }
        match authorization::key_material(&typed) {
            Ok(key) => Some((device, key)),
            Err(error) => {
                self.settings_notice("Not a Public Key", &error, cx);
                None
            }
        }
    }

    /// Prepare Administrator Request: kept, for someone else to install.
    fn prepare_authorization(&mut self, host: &str, cx: &mut Context<Self>) {
        let Some((device, key)) = self.typed_authorization(cx) else { return };
        let record = Authorization::new(host, &key, &device, PREPARED, "awaitingAdministrator");
        self.change_library(cx, |library| library.keep_authorization(&record, &DeviceKeychain));
    }

    /// Install Public Key on This Host, over a connection already logged in.
    /// The record is kept before the server is touched, so a revoke can find
    /// the line even if the network drops after it was written.
    fn install_authorization(&mut self, host: &str, cx: &mut Context<Self>) {
        let Some((device, key)) = self.typed_authorization(cx) else { return };
        let Some(session) = self.connected(host) else {
            self.change_library(cx, |_| Err(NOT_CONNECTED.into()));
            return;
        };
        let existing = self.library.as_ref().and_then(|library| library.installed(host, &key));
        let mut record = existing
            .unwrap_or_else(|| Authorization::new(host, &key, &device, INSTALLED_HERE, "failed"));
        let mut kept = Ok(());
        self.change_library(cx, |library| {
            kept = library.keep_authorization(&record, &DeviceKeychain);
            kept.clone()
        });
        if kept.is_err() {
            return;
        }
        self.run_authorization(session, record.clone(), false, cx, move |result| {
            match result {
                Ok(()) => {
                    record.state = "installed".into();
                    record.detail =
                        Some("Installed. Verify by logging in from the new device.".into());
                }
                Err(error) => record.detail = Some(error),
            }
            record
        });
    }

    /// Install This Device's Key: the Secure Enclave key, made if this
    /// device has none, installed as any other device's key is — so it is
    /// listed, synced and removed like them (Decisions/0035).
    fn install_device_key(&mut self, host: &str, cx: &mut Context<Self>) {
        let key = match crate::platform::device_key::made() {
            Ok(key) => key,
            Err(error) => return self.settings_notice("Could Not Make a Device Key", &error, cx),
        };
        let name = self.computer_name().unwrap_or_else(super::tunnel::device_name);
        let Some(form) = self.host_form() else { return };
        form.device = name;
        form.public_key = key.public_key();
        self.install_authorization(host, cx);
    }

    /// Remove This Authorization: pending until the server has let go of it.
    fn revoke_authorization(&mut self, mut record: Authorization, cx: &mut Context<Self>) {
        record.state = "revocationPending".into();
        let pending = record.clone();
        self.change_library(cx, |library| library.keep_authorization(&pending, &DeviceKeychain));
        let Some(session) = self.connected(&record.host) else {
            self.change_library(cx, |_| Err(NOT_CONNECTED_REVOKE.into()));
            return;
        };
        self.run_authorization(session, record.clone(), true, cx, move |result| {
            match result {
                Ok(()) => record.state = "revoked".into(),
                Err(error) => record.detail = Some(error),
            }
            record
        });
    }

    /// A terminal already logged in to `host`, whose lease runs a command.
    pub(super) fn connected(
        &self,
        host: &str,
    ) -> Option<std::sync::Arc<cordis_core::TerminalSession>> {
        let host = self.hosts.iter().find(|h| h.id == host)?;
        self.lease_for(host)
    }

    /// Runs the script for `record` on the session's lease, off the window's
    /// thread, and keeps what `finish` makes of the outcome.
    fn run_authorization(
        &mut self,
        session: std::sync::Arc<cordis_core::TerminalSession>,
        record: Authorization,
        remove: bool,
        cx: &mut Context<Self>,
        finish: impl FnOnce(Result<(), String>) -> Authorization + 'static,
    ) {
        let script = match authorization::script(&record, remove) {
            Ok(script) => script,
            Err(error) => return self.change_library(cx, |_| Err(error)),
        };
        if let Some(form) = self.host_form() {
            form.applying = true;
        }
        let run = self.runtime.spawn(async move {
            let connection = session.connection().ok_or_else(|| NOT_CONNECTED.to_owned())?;
            let output = connection.execute(&script).await.map_err(|error| error.to_string())?;
            if output.status == Some(0) {
                Ok(())
            } else {
                Err(authorization::failure(output.status))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = run.await.unwrap_or_else(|error| Err(error.to_string()));
            let record = finish(result);
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = this.host_form() {
                    form.applying = false;
                }
                this.change_library(cx, |library| {
                    library.keep_authorization(&record, &DeviceKeychain)
                });
                this.show_settings(cx);
            });
        })
        .detach();
    }
}
