//! Files: every terminal carries a browser of the machine its shell is on,
//! kept in the inspector beside it. This is the browser itself, painted by
//! nothing: what it lists, chooses, previews and moves, and the plugin the
//! host registers. `cordis-plugin-files` paints it with GPUI.
//!
//! The host mounts the painted view. The same contract's panel path is what
//! Ports and Tmux use; this one leaves the panel empty. Listings, previews
//! and transfers go through [`cordis_plugin::FileShelf`].

pub mod actions;
pub mod drag;
pub mod find;
pub mod model;
pub mod paths;
pub mod prefs;
pub mod quicklook;
pub mod save;
pub mod selection;
pub mod transfers;
pub mod upload;

use std::any::Any;
use std::sync::Arc;

use cordis_plugin::{
    Accessory, Attachment, BoxFuture, Command, Host, LinkAction, Metadata, Offer, Placement,
    Plugin, Pointed, Row, SettingsEvent, Tab,
};
use model::Inner;

pub const ID: &str = "dev.cordis.files";

/// Paints a tab's browser: the view the host mounts in the inspector.
pub type Paint = fn(Arc<Inner>) -> Arc<dyn Any + Send + Sync>;
const SYMBOL: &str = "folder";
/// The link action that shows a printed path in Finder or File Explorer.
pub const SHOW_LOCALLY: &str = "showInFileManager";
/// What a printed path that is not there says, by the link.
pub const NOT_FOUND: &str = "File Not Found";
/// What the browser says when where the terminal works cannot be found.
pub const NO_WORKING_DIRECTORY: &str = "Working directory unknown.";

/// The plugin, painted by `paint`.
pub struct Files {
    paint: Paint,
}

struct FilesTab {
    inner: Arc<Inner>,
    canvas: Arc<dyn Any + Send + Sync>,
}

impl Files {
    pub fn new(paint: Paint) -> Self {
        Self { paint }
    }

    fn open(&self, tab: Tab) -> FilesTab {
        let inner = Arc::new(Inner::new(tab.host, tab.surface, tab.files));
        let canvas = (self.paint)(Arc::clone(&inner));
        FilesTab { inner, canvas }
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
        Some(Accessory {
            symbol: SYMBOL.into(),
            name: "Files".into(),
            placement: Placement::Inspector,
        })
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
    fn connection_changed(&mut self, lease: Option<Arc<dyn cordis_plugin::Lease>>) {
        if lease.is_some() {
            self.inner.connection_restored();
        }
    }

    fn inspector(&self) -> cordis_plugin::Panel {
        cordis_plugin::Panel::default()
    }

    fn canvas(&self) -> Option<Arc<dyn Any + Send + Sync>> {
        Some(Arc::clone(&self.canvas))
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
        let reach = self.inner.reach();
        ["open", "edit", "reveal", SHOW_LOCALLY, "download"]
            .into_iter()
            .zip([
                "Quick Look",
                "Open in Editor",
                "Show in Files",
                cordis_plugin::text::SHOW_IN_FILE_MANAGER,
                "Download",
            ])
            .filter(|(id, _)| match *id {
                "edit" => reach.editing,
                SHOW_LOCALLY => reach.on_this_machine,
                _ => true,
            })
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
