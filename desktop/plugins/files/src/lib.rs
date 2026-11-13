//! Files: every terminal carries a browser of the machine its shell is on,
//! kept in the inspector beside it.
//!
//! The browser is painted by the plugin. The host mounts that view. The
//! same contract's panel path is what Ports and Tmux use; this one leaves
//! the panel empty. Listings, previews and transfers go through
//! [`tether_plugin::FileShelf`].

#[cfg(any(test, feature = "gpui"))]
mod actions;
#[cfg(any(test, feature = "gpui"))]
mod drag;
#[cfg(any(test, feature = "gpui"))]
mod find;
mod model;
mod paths;
mod prefs;
mod quicklook;
mod save;
mod selection;
mod transfers;
mod upload;

#[cfg(feature = "gpui")]
mod view;

use std::sync::Arc;

use model::Inner;
use tether_plugin::{
    Accessory, Attachment, BoxFuture, Command, Host, LinkAction, Metadata, Offer, Plugin, Pointed,
    Row, SettingsEvent, Tab,
};

pub const ID: &str = "dev.tether.files";
const SYMBOL: &str = "folder";

#[derive(Default)]
pub struct Files;

struct FilesTab {
    inner: Arc<Inner>,
    #[cfg(feature = "gpui")]
    canvas: Arc<tether_plugin::draw::Canvas>,
}

impl Files {
    fn open(&self, tab: Tab) -> FilesTab {
        let inner = Arc::new(Inner::new(tab.host, tab.surface, tab.files));
        #[cfg(feature = "gpui")]
        let canvas = Arc::new(view::canvas(Arc::clone(&inner)));
        FilesTab {
            inner,
            #[cfg(feature = "gpui")]
            canvas,
        }
    }
}

impl Plugin for Files {
    fn metadata(&self) -> Metadata {
        Metadata {
            id: ID.into(),
            name: "Files".into(),
            symbol: SYMBOL.into(),
            summary: "Browse, preview and move files where the shell is.".into(),
        }
    }

    fn accessory(&self) -> Option<Accessory> {
        Some(Accessory { symbol: SYMBOL.into(), name: "Files".into() })
    }

    fn attach(&self, tab: Tab) -> Box<dyn Attachment> {
        Box::new(self.open(tab))
    }

    fn commands(&self) -> Vec<Command> {
        COMMANDS
            .into_iter()
            .map(|(id, title)| Command { id: id.into(), title: title.into(), chord: None })
            .collect()
    }

    fn settings(&self, host: &dyn Host) -> Vec<Row> {
        prefs::rows(host)
    }

    fn setting(&self, host: &dyn Host, event: &SettingsEvent) {
        prefs::setting(host, event);
    }
}

/// What the menus and the palette offer, by id and title.
const COMMANDS: [(&str, &str); 4] = [
    ("refresh", "Refresh"),
    ("newFolder", "New Folder"),
    ("home", "Home"),
    ("hidden", "Toggle Hidden Files"),
];

impl Attachment for FilesTab {
    fn connection_changed(&mut self, lease: Option<Arc<dyn tether_plugin::Lease>>) {
        if lease.is_some() {
            self.inner.connection_restored();
        }
    }

    fn inspector(&self) -> tether_plugin::Panel {
        tether_plugin::Panel::default()
    }

    fn canvas(&self) -> Option<Arc<dyn std::any::Any + Send + Sync>> {
        #[cfg(feature = "gpui")]
        {
            Some(Arc::clone(&self.canvas) as Arc<dyn std::any::Any + Send + Sync>)
        }
        #[cfg(not(feature = "gpui"))]
        {
            None
        }
    }

    fn shown(&mut self, on: bool) {
        self.inner.shown(on);
    }

    fn close(&mut self) {
        self.inner.close();
    }

    fn commands(&self) -> Vec<Offer> {
        COMMANDS
            .into_iter()
            .map(|(id, title)| Offer { id: id.into(), title: title.into() })
            .collect()
    }

    fn command(&mut self, id: &str) {
        let inner = Arc::clone(&self.inner);
        match id {
            "refresh" => inner.reload(),
            "newFolder" => inner.new_folder(),
            "home" => inner.go_home(),
            "hidden" => inner.toggle_hidden(),
            _ => {}
        }
    }

    fn link_actions(&self, _pointed: &Pointed) -> Vec<LinkAction> {
        if !self.inner.connected() {
            return Vec::new();
        }
        let supports_editing = self.inner.supports_editing();
        ["open", "edit", "reveal", "download"]
            .into_iter()
            .zip(["Quick Look", "Open in Editor", "Show in Files", "Download"])
            .filter(|(id, _)| *id != "edit" || supports_editing)
            .map(|(id, title)| LinkAction { id: id.into(), title: title.into() })
            .collect()
    }

    fn open_link(
        &mut self,
        id: &str,
        pointed: Pointed,
        directory: Option<BoxFuture<Option<String>>>,
    ) {
        self.inner.perform(id, pointed, directory);
    }

    fn receive_files(&mut self, paths: &[String]) -> bool {
        self.inner.receive_files(paths.to_vec())
    }
}

impl Drop for FilesTab {
    fn drop(&mut self) {
        self.inner.close();
    }
}

#[cfg(test)]
mod tests;
