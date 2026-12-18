//! What the host asks of an installed package beyond `cordis-plugin`.
//!
//! A package is a [`Plugin`] like any other. Its pages, the calls they
//! make, and what its manifest declares for a person to allow are the web
//! host's own business: no built-in plugin has a page, so none of this is in
//! the contract (Decisions/0030). The host keeps a package as a [`Package`]
//! beside the plugin it registers.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cordis_plugin::{Attachment, Host, Plugin, Tab};

/// A call from a page into the host. `payload` and the returned text are JSON.
/// The host runs [`PageCall::call`] off the thread that draws the window:
/// a question waits there.
pub trait PageCall: Send + Sync {
    fn call(&self, method: &str, payload: &str) -> String;

    /// JSON values waiting for the page, oldest first. The host delivers
    /// them and the list is empty afterwards.
    fn take_events(&self) -> Vec<String> {
        Vec::new()
    }

    /// Asks the host to draw again, so a reply reaches the page.
    fn wake(&self) {}

    /// The visible page may report its preferred popover height in points.
    fn panel_height(&self) -> Option<f32> {
        None
    }

    fn activate(&self, _token: &str) {}

    fn reply_queued(&self) {}

    fn page_closed(&self) {}
}

/// A page the host may show. The files and the call are named here;
/// nothing here opens a view.
#[derive(Clone)]
pub struct WebPage {
    pub root: PathBuf,
    pub entry: PathBuf,
    pub call: Arc<dyn PageCall>,
}

/// The page an attachment shows once its inspector has been on screen.
#[derive(Clone)]
pub struct AttachedPage {
    page: WebPage,
    started: Arc<AtomicBool>,
}

impl AttachedPage {
    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn new(page: WebPage, started: Arc<AtomicBool>) -> Self {
        Self { page, started }
    }

    /// The page, once shown and while its entry is a plain file.
    pub fn page(&self) -> Option<WebPage> {
        let present = std::fs::symlink_metadata(&self.page.entry)
            .is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink());
        (self.started.load(Ordering::SeqCst) && present).then(|| self.page.clone())
    }
}

/// What a package's manifest asks a person to allow. Installing, updating
/// or reloading it allows all of it; Settings ▸ Extensions withdraws it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Declared {
    /// Exact endpoints a page may open a stream from (`network`).
    pub network_urls: Vec<String>,
    /// The page may also POST and PUT to those endpoints (`network.write`).
    pub network_writes: bool,
    /// The settings address of a companion app the page may start and read
    /// published settings from (`companion`).
    pub companion: Option<String>,
    /// The page may send notifications to the person's other devices
    /// (`devices.notify`).
    pub devices: bool,
}

impl Declared {
    /// Every address a grant names: the endpoints, then the companion's.
    pub fn addresses(&self) -> Vec<String> {
        self.network_urls.iter().chain(&self.companion).cloned().collect()
    }

    /// What a person is asked to allow, one line each.
    pub fn consent_lines(&self) -> Vec<String> {
        let access = if self.network_writes { "read and write" } else { "read" };
        let endpoints = self.network_urls.iter().map(|url| format!("{url} ({access})"));
        let companion = self.companion.iter().map(|url| format!("{url} (companion app)"));
        let devices =
            self.devices.then(|| "Notifications on your other devices (iCloud)".to_owned());
        endpoints.chain(companion).chain(devices).collect()
    }
}

/// An installed web package: a [`Plugin`], and what only the web host asks of it.
pub trait Package: Plugin {
    /// What its manifest asks a person to allow.
    fn declared(&self) -> Declared {
        Declared::default()
    }

    /// The page a status or tab-indicator contribution keeps running.
    fn background_page(&self, _host: Arc<dyn Host>) -> Option<WebPage> {
        None
    }

    /// A status panel independent of terminal attachments.
    fn status_page(&self, _host: Arc<dyn Host>) -> Option<WebPage> {
        None
    }

    /// [`Plugin::attach`], with the page the host shows for it.
    fn attach_page(&self, tab: Tab) -> (Box<dyn Attachment>, Option<AttachedPage>) {
        (self.attach(tab), None)
    }

    /// Another process published a newer copy of this package where it
    /// was read from (`--update-plugin`, a developer's script): the host
    /// reads it again (`reopen`) and rebinds it.
    fn replaced_on_disk(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grant_names_the_endpoints_and_the_companion_and_says_what_each_allows() {
        let declared = Declared {
            network_urls: vec!["https://example.com/events".into()],
            network_writes: true,
            companion: Some("example://settings".into()),
            devices: true,
        };
        assert_eq!(declared.addresses(), ["https://example.com/events", "example://settings"]);
        assert_eq!(
            declared.consent_lines(),
            [
                "https://example.com/events (read and write)",
                "example://settings (companion app)",
                "Notifications on your other devices (iCloud)"
            ]
        );
        assert!(Declared::default().addresses().is_empty());
    }
}
