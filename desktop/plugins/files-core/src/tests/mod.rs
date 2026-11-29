//! The browser against a far side in memory (`tether_plugin::testing`).
//! Work the browser spawns is counted, not run: each test awaits the
//! piece it is about.

mod actions;
mod browse;
mod find;
mod select;
mod transfers;

use std::sync::Arc;

use tether_plugin::testing::{Blank, FakeHost, FakeShelf};
use tether_plugin::{FileEntry, FileKind, FileShelf, Tab};

use super::{Files, FilesTab};
use crate::model::Row;
use crate::paths::join;

pub(super) fn entry(directory: &str, name: &str, kind: FileKind, size: u64) -> FileEntry {
    FileEntry { name: name.into(), path: join(directory, name), kind, size }
}

/// The plugin, painted by nothing: these tests are about the browser.
pub(super) fn plugin() -> Files {
    Files::new(|_| Arc::new(()))
}

pub(super) fn browser(
    directory: Option<&str>,
    shelf: Option<Arc<FakeShelf>>,
) -> (FilesTab, Arc<FakeHost>, Arc<Blank>) {
    let host = Arc::new(FakeHost::default());
    let surface = Blank::shared();
    if let Some(directory) = directory {
        *surface.directory.lock().unwrap() = Some(directory.into());
    }
    let tab = plugin().open(Tab {
        host_id: "lab".into(),
        host_label: "lab".into(),
        lease: None,
        host: host.clone(),
        surface: surface.clone(),
        files: shelf.map(|shelf| shelf as Arc<dyn FileShelf>),
    });
    (tab, host, surface)
}

/// A browser open on `/home/a`, holding `names` as files of three bytes.
pub(super) fn open_on(names: &[&str]) -> (FilesTab, Arc<FakeHost>, Arc<Blank>, Arc<FakeShelf>) {
    let shelf = FakeShelf::new("/home/a");
    for name in names {
        shelf.put("/home/a", entry("/home/a", name, FileKind::File, 3));
    }
    let (tab, host, surface) = browser(Some("/home/a"), Some(Arc::clone(&shelf)));
    tether_plugin::testing::block_on(tab.inner.open_browser());
    (tab, host, surface, shelf)
}

pub(super) fn rows(tab: &FilesTab) -> Vec<Row> {
    tab.inner.rows(0..usize::MAX)
}

pub(super) fn names(tab: &FilesTab) -> Vec<String> {
    rows(tab).into_iter().map(|row| row.name).collect()
}
