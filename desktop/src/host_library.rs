//! The host library this window owns: the hosts it lists, a password kept
//! after a login, and this machine's SSH configuration read into it.
//!
//! This host is the library's one writer (it replaces the Mac app), so it
//! holds the snapshot and writes it whole, as `HostStore` did.

use gpui::Context;
use tether_desktop::config_import::{self, Importer};
use tether_desktop::dialog::{Action, Dialog, Role};
use tether_desktop::hosts::{self, Host};
use tether_desktop::library::Library;

use crate::platform::DeviceKeychain;
use crate::workspace::Desktop;

/// The library on this machine; `None` when it cannot be opened, and the
/// list is this machine alone.
pub(crate) fn open() -> Option<Library> {
    let path = hosts::library_path()?;
    Library::open(&path).map_err(|error| eprintln!("tether-desktop: library: {error}")).ok()
}

impl Desktop {
    /// This machine first, then the library by label.
    pub(crate) fn listed(&self) -> Vec<Host> {
        let library = self.library.as_ref().map(Library::hosts).unwrap_or_default();
        std::iter::once(Host::local()).chain(library).collect()
    }

    pub(crate) fn refresh_hosts(&mut self, cx: &mut Context<Self>) {
        self.hosts = self.listed();
        self.sync(cx);
    }

    /// `WorkspaceView.keep`: the host saved as it stands, with the password
    /// that worked — or a notice saying why not.
    pub(crate) fn keep_password(&mut self, host: &Host, typed: String, cx: &mut Context<Self>) {
        let failed = match self.library.as_mut() {
            None => Some("Identity database unavailable.".to_owned()),
            Some(library) => match library.edit_of(&host.id) {
                None => Some("This host is no longer in the list.".to_owned()),
                Some(mut edit) => {
                    edit.password = Some(typed);
                    library.save(&edit, &DeviceKeychain).err()
                }
            },
        };
        self.reconcile_config();
        self.refresh_hosts(cx);
        if let Some(problem) = failed {
            let title = format!("Could Not Save Password for {}", host.display_name());
            let dialog = Dialog::new(title, Some(problem), Vec::new(), vec![Action::cancel("OK")]);
            let asker = self.asker(None);
            cx.spawn(async move |_, _| drop(asker.ask(dialog).await)).detach();
        }
    }

    /// What changed in `~/.ssh/config`, read into the library quietly: an
    /// edited stanza updates its host; one nobody touched undoes nothing.
    pub(crate) fn reconcile_config(&mut self) {
        let (Some(library), Some(location)) = (self.library.as_mut(), config_import::location())
        else {
            return;
        };
        let Some(mut importer) = Importer::new(library, &DeviceKeychain, &location) else { return };
        if let Err(error) = importer.reconcile() {
            eprintln!("tether-desktop: ssh config: {error}");
        }
    }

    /// At launch: when the file would change a host, asks whether to copy
    /// it over the library (`offerConfigurationImport`). Declining leaves
    /// both until the next launch.
    pub(crate) fn offer_import(&mut self, cx: &mut Context<Self>) {
        self.reconcile_config();
        self.refresh_hosts(cx);
        let (Some(library), Some(location)) = (self.library.as_mut(), config_import::location())
        else {
            return;
        };
        let Some(importer) = Importer::new(library, &DeviceKeychain, &location) else { return };
        let Some(offer) = importer.offer(&config_import::when) else { return };
        let message = offer.modified.map(config_import::when);
        let dialog = Dialog::confirm(offer.source, message, "Import", Role::Confirm, Vec::new())
            .with_detail(offer.diff);
        let asker = self.asker(None);
        cx.spawn(async move |this, cx| {
            if asker.ask(dialog).await.is_none() {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.import_config();
                this.refresh_hosts(cx);
            });
        })
        .detach();
    }

    /// Copies the file over the hosts it names (`importConfiguration`).
    pub(crate) fn import_config(&mut self) {
        let (Some(library), Some(location)) = (self.library.as_mut(), config_import::location())
        else {
            return;
        };
        let Some(mut importer) = Importer::new(library, &DeviceKeychain, &location) else { return };
        if let Err(error) = importer.import_all() {
            eprintln!("tether-desktop: ssh config import: {error}");
        }
    }
}
