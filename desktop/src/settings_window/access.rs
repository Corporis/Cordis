//! Settings ▸ Network's Cloudflare Access (Decisions/0026): who may sign in
//! through a browser, the machines Cordis made in the account, and the
//! devices let in to them. Everything shown is read from the account; the
//! remote is the truth.

use cordis_desktop_core::cloudflare::API_TOKEN_ITEM;
use cordis_desktop_core::cloudflare::admin::{Account, Machine, shown_name};
use cordis_desktop_core::cloudflare::api::{Client, Curl};
use cordis_desktop_core::dialog::{Dialog, Role};
use cordis_desktop_core::library::HostEdit;
use cordis_desktop_core::settings::{Page as Route_, Section};
use gpui::Context;
use serde_json::{Value, json};

use super::Draft;
use super::tunnel::{api_proxy, kept_devices, store_devices};
use crate::platform::secrets;
use crate::workspace::Desktop;

impl Desktop {
    /// Reads the account once the page is shown with a token kept, and
    /// again when asked.
    pub(super) fn load_cloudflare_if_shown(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = &self.settings else { return };
        let idle = settings.cloudflare.inventory.is_none() && !settings.cloudflare.loading;
        if settings.route.section == Section::Network && idle {
            self.load_cloudflare(cx);
        }
    }

    pub(super) fn load_cloudflare(&mut self, cx: &mut Context<Self>) {
        let known: Vec<String> =
            self.hosts.iter().filter_map(|h| h.tunnel_account.clone()).collect();
        self.cloudflare_work(cx, move |client| client.inventory(&known).map_err(|e| e.to_string()));
    }

    /// Runs `work` with the account's client off the window's thread; what
    /// it reads becomes the page's.
    fn cloudflare_work(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Client<'_>) -> Result<Vec<Account>, String> + Send + 'static,
    ) {
        let Ok(Some(token)) = secrets::read(secrets::CREDENTIALS, API_TOKEN_ITEM) else { return };
        let Some(settings) = &mut self.settings else { return };
        settings.cloudflare.loading = true;
        let proxy = api_proxy();
        let job = self.runtime.spawn_blocking(move || {
            let curl = Curl { proxy };
            work(&Client::new(token, &curl))
        });
        cx.spawn(async move |this, cx| {
            let read = job.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |this, cx| {
                if let Some(settings) = &mut this.settings {
                    settings.cloudflare.loading = false;
                    settings.cloudflare.inventory = Some(read);
                }
                this.show_settings(cx);
            });
        })
        .detach();
    }

    /// Sign-In Emails as typed.
    pub(super) fn edit_emails(&mut self, text: String) {
        if let Some(settings) = &mut self.settings {
            settings.cloudflare.emails = Some(text);
        }
    }

    /// Save Emails: the people policy in every account Access can be read
    /// in, then the account read again.
    pub(super) fn save_emails(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = &mut self.settings else { return };
        let Some(typed) = settings.cloudflare.emails.clone() else { return };
        let emails = match emails(&typed) {
            Ok(emails) => emails,
            Err(problem) => {
                settings.cloudflare.problem = Some(problem);
                return;
            }
        };
        let accounts = accounts_with_access(settings.cloudflare.inventory.as_ref());
        settings.cloudflare.emails = None;
        settings.cloudflare.problem = None;
        let known: Vec<String> =
            self.hosts.iter().filter_map(|h| h.tunnel_account.clone()).collect();
        self.cloudflare_work(cx, move |client| {
            for account in &accounts {
                client.set_people(account, &emails).map_err(|e| e.to_string())?;
            }
            client.inventory(&known).map_err(|e| e.to_string())
        });
    }

    /// A machine's Remove Tunnel. One a host has is that host's Remove
    /// Tunnel, connector and all; one found only in the account goes from
    /// Cloudflare, with its record and its Access application.
    pub(super) fn drop_machine(&mut self, target: &str, cx: &mut Context<Self>) {
        let Some(machine) = self.machine(target) else { return };
        let owner = self.hosts.iter().find(|host| {
            host.tunnel_account.as_deref() == Some(machine.account.as_str())
                && host.tunnel.is_some()
                && host.tunnel == machine.hostname
        });
        if let Some(owner) = owner.map(|host| host.id.clone()) {
            return self.remove_tunnel(&owner, cx);
        }
        let dialog = Dialog::confirm(
            format!("Remove the Tunnel {}?", shown_name(&machine.name)),
            None,
            "Remove",
            Role::Destructive,
            Vec::new(),
        );
        let Some(reply) = self.ask_in_settings(&dialog, cx) else { return };
        let known: Vec<String> =
            self.hosts.iter().filter_map(|h| h.tunnel_account.clone()).collect();
        cx.spawn(async move |this, cx| {
            if !reply.await.ok().flatten().is_some_and(|r| dialog.affirms(&r)) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.cloudflare_work(cx, move |client| {
                    let hostname = machine.hostname.clone().unwrap_or_default();
                    if !hostname.is_empty()
                        && let Some(app) = client
                            .cordis_app_at(&machine.account, &hostname)
                            .map_err(|e| e.to_string())?
                    {
                        client.unprotect(&machine.account, &app).map_err(|e| e.to_string())?;
                    }
                    client
                        .remove(&machine.account, &machine.id, &hostname)
                        .map_err(|e| e.to_string())?;
                    client.inventory(&known).map_err(|e| e.to_string())
                });
                this.show_settings(cx);
            });
        })
        .detach();
    }

    /// A machine found in the account and in no host: the new-host editor,
    /// with its name and tunnel filled in. The SSH user is the
    /// person's to give; the tunnel's identifiers are kept once it is saved.
    pub(super) fn adopt_machine(&mut self, target: &str) {
        let Some(machine) = self.machine(target) else { return };
        let Some(hostname) = machine.hostname.clone() else { return };
        let mut draft = Draft::blank();
        let label = shown_name(&machine.name);
        draft.edit = HostEdit {
            method: Some(cordis_desktop_core::hosts::ConnectionMethod::Tunnel),
            label: label.to_owned(),
            tunnel: Some(hostname.clone()),
            ..draft.edit
        };
        let Some(settings) = &mut self.settings else { return };
        settings.route = settings.route.choosing(Section::Identities).pushed(Route_::NewHost);
        settings.draft = Some(draft);
        settings.adopting = Some(json!({
            "hostname": hostname,
            "tunnelID": machine.id,
            "accountID": machine.account,
        }));
    }

    /// Once a host with the adopted tunnel's hostname is saved, the tunnel
    /// it was found as is what its record carries.
    pub(super) fn adopted(&mut self, id: &str, edit: &HostEdit, cx: &mut Context<Self>) {
        let Some(record) = self.settings.as_mut().and_then(|s| s.adopting.take()) else { return };
        if edit.tunnel.as_deref().map(str::trim) != record["hostname"].as_str() {
            return;
        }
        let record: Value = record;
        self.change_library(cx, |library| {
            library.set_tunnel(id, Some(record), &crate::platform::DeviceKeychain)
        });
    }

    /// A device's Revoke: its token out of every Cordis application, and
    /// gone. This device's own is forgotten here too.
    pub(super) fn revoke_device(&mut self, target: &str, cx: &mut Context<Self>) {
        let Some((account, id)) = target.split_once(':') else { return };
        let name = self
            .cloudflare_accounts()
            .iter()
            .filter_map(|a| a.access.as_ref().ok())
            .flat_map(|(devices, _)| devices.iter())
            .find(|device| device.id == id)
            .map_or_else(|| "Device".to_owned(), |d| shown_name(&d.name).to_owned());
        let dialog = Dialog::confirm(
            format!("Revoke {name}?"),
            None,
            "Revoke",
            Role::Destructive,
            Vec::new(),
        );
        let Some(reply) = self.ask_in_settings(&dialog, cx) else { return };
        let (account, id) = (account.to_owned(), id.to_owned());
        let known: Vec<String> =
            self.hosts.iter().filter_map(|h| h.tunnel_account.clone()).collect();
        cx.spawn(async move |this, cx| {
            if !reply.await.ok().flatten().is_some_and(|r| dialog.affirms(&r)) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let mine: Vec<_> = kept_devices();
                if mine.iter().any(|d| d.id == id) {
                    let rest: Vec<_> = mine.into_iter().filter(|d| d.id != id).collect();
                    if let Err(problem) = store_devices(&rest)
                        && let Some(settings) = &mut this.settings
                    {
                        settings.cloudflare.problem = Some(problem);
                    }
                }
                this.cloudflare_work(cx, move |client| {
                    client.revoke(&account, &id).map_err(|e| e.to_string())?;
                    client.inventory(&known).map_err(|e| e.to_string())
                });
                this.show_settings(cx);
            });
        })
        .detach();
    }

    /// The ids of the service tokens this device keeps.
    pub(super) fn devices_here(&self) -> Vec<String> {
        kept_devices().into_iter().map(|device| device.id).collect()
    }

    fn cloudflare_accounts(&self) -> Vec<Account> {
        self.settings
            .as_ref()
            .and_then(|s| s.cloudflare.inventory.clone())
            .and_then(Result::ok)
            .unwrap_or_default()
    }

    /// `account:tunnel`, as the page wrote it.
    fn machine(&self, target: &str) -> Option<Machine> {
        let (account, id) = target.split_once(':')?;
        self.cloudflare_accounts()
            .into_iter()
            .flat_map(|a| a.machines)
            .find(|machine| machine.account == account && machine.id == id)
    }
}

/// The accounts whose Access the token can read.
fn accounts_with_access(inventory: Option<&Result<Vec<Account>, String>>) -> Vec<String> {
    match inventory {
        Some(Ok(accounts)) => {
            accounts.iter().filter(|a| a.access.is_ok()).map(|a| a.id.clone()).collect()
        }
        _ => Vec::new(),
    }
}

/// Emails as typed: separated by commas, spaces or lines, each one
/// something@somewhere, at least one.
fn emails(typed: &str) -> Result<Vec<String>, String> {
    let emails: Vec<String> = typed
        .split([',', ';', ' ', '\n', '\t'])
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .map(str::to_owned)
        .collect();
    if emails.is_empty() {
        return Err("Give at least one email.".into());
    }
    if let Some(bad) = emails.iter().find(|email| {
        let Some((user, domain)) = email.split_once('@') else { return true };
        user.is_empty() || !domain.contains('.') || domain.starts_with('.') || domain.ends_with('.')
    }) {
        return Err(format!("{bad} is not an email."));
    }
    Ok(emails)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails_are_split_and_each_checked() {
        assert_eq!(emails("a@x.org, b@y.org\nc@z.io").unwrap(), ["a@x.org", "b@y.org", "c@z.io"]);
        assert!(emails("  ").is_err());
        assert!(emails("a@x.org nobody").is_err());
        assert!(emails("@x.org").is_err());
        assert!(emails("a@localhost").is_err());
    }
}
