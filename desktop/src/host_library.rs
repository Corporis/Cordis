//! The host library this window owns: the hosts it lists, a password kept
//! after a login, and this machine's SSH configuration read into it.
//!
//! This host is the library's one writer (Decisions/0029): it holds the
//! snapshot and writes it whole; the Apple services only hand it changes.

use cordis_desktop_core::config_import::{self, Importer};
use cordis_desktop_core::dialog::{Dialog, Role};
use cordis_desktop_core::hosts::{self, Host};
use cordis_desktop_core::library::Library;
use gpui::Context;

use crate::platform::DeviceKeychain;
use crate::workspace::Desktop;

/// What a person is told when the library cannot be opened at launch.
pub(crate) const UNOPENED: &str = "Could Not Open Hosts";
/// Why a change could not be made: there is no library to make it in.
pub(crate) const UNAVAILABLE: &str = "The host library is not open.";
const IMPORT_FAILED: &str = "Could Not Import SSH Configuration";

/// The library on this machine, or why it cannot be opened — the list is
/// then this machine alone.
pub(crate) fn open() -> Result<Library, String> {
    let path = hosts::library_path()
        .ok_or_else(|| "This account has no Application Support folder.".to_owned())?;
    Library::open(&path).inspect_err(|error| eprintln!("cordis-desktop: library: {error}"))
}

/// "Delete <name>?": the one question deleting a host asks, wherever it
/// is asked — its own page in Settings, or a phone's host list.
pub(crate) fn delete_question(name: &str) -> Dialog {
    Dialog::confirm(
        format!("Delete {name}?"),
        Some("Its key, password and two-factor secret are removed from every device.".into()),
        "Delete",
        Role::Destructive,
        Vec::new(),
    )
}

impl Desktop {
    /// Deletes host `id` from the library, its secrets with it, and lists
    /// what is left. The error is why it could not.
    pub(crate) fn delete_host(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let deleted = match self.library.as_mut() {
            Some(library) => library.delete(id, &DeviceKeychain),
            None => Err(UNAVAILABLE.into()),
        };
        self.refresh_hosts(cx);
        deleted
    }

    /// This machine first, then the library by label, then the Macs
    /// continued from this run (Handoff), which the library never holds.
    pub(crate) fn listed(&self) -> Vec<Host> {
        let library = self.library.as_ref().map(Library::hosts).unwrap_or_default();
        let here = if crate::platform::local_shell() {
            Some(Host::local())
        } else if crate::platform::this_mac() {
            cordis_desktop_core::home::account_name().map(|user| {
                let keyed = crate::platform::secrets::read(
                    crate::platform::secrets::CREDENTIALS,
                    cordis_desktop_core::hosts::THIS_MAC_KEY,
                )
                .is_ok_and(|key| key.is_some());
                Host::this_mac(&user, keyed)
            })
        } else {
            None
        };
        here.into_iter()
            .chain(library)
            .chain(self.continued.iter().map(|mac| mac.host.clone()))
            .collect()
    }

    /// The hosts listed again after a change, and the Apple services
    /// handed the library as it now stands.
    pub(crate) fn refresh_hosts(&mut self, cx: &mut Context<Self>) {
        self.report_release(cx);
        self.exchange_library(false, cx);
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
            self.tell(Dialog::notice(title, problem), cx);
        }
    }

    /// A notice over the workspace, from code that holds no window.
    pub(crate) fn tell(&self, dialog: Dialog, cx: &mut Context<Self>) {
        let asker = self.asker(None);
        cx.spawn(async move |_, _| drop(asker.ask(dialog).await)).detach();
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
            eprintln!("cordis-desktop: ssh config: {error}");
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
                let imported = this.import_config();
                this.refresh_hosts(cx);
                if let Err(error) = imported {
                    this.tell(Dialog::notice(IMPORT_FAILED, error), cx);
                }
            });
        })
        .detach();
    }

    /// Copies the file over the hosts it names (`importConfiguration`), or
    /// says why it could not.
    pub(crate) fn import_config(&mut self) -> Result<(), String> {
        let library =
            self.library.as_mut().ok_or_else(|| "The host library is not open.".to_owned())?;
        let location = config_import::location()
            .ok_or_else(|| "This account has no home folder.".to_owned())?;
        let mut importer = Importer::new(library, &DeviceKeychain, &location)
            .ok_or_else(|| format!("{} could not be read.", location.display()))?;
        importer.import_all().map_err(|error| error.to_string())
    }

    /// Settings ▸ Import: the same copy, its failure told over Settings.
    pub(crate) fn import_config_from_settings(&mut self, cx: &mut Context<Self>) {
        let imported = self.import_config();
        self.refresh_hosts(cx);
        if let Err(error) = imported {
            self.settings_notice(IMPORT_FAILED, &error, cx);
        }
    }
}
