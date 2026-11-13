//! Quick Look (`QuickLook`): a file fetched whole into a copy that can be
//! fetched again, then shown in the platform's previewer — the one
//! Finder's space bar opens. Where there is none, the short preview under
//! the list is what is shown.

use std::sync::Arc;

use tether_plugin::{FileEntry, FileKind, text};

use crate::model::Inner;
use crate::transfers::Direction;

impl Inner {
    /// Shows one file (`look_all`).
    pub(crate) async fn look(self: &Arc<Self>, entry: FileEntry) {
        self.look_all(vec![entry]).await;
    }

    /// Shows the files among `entries`, asking first when one is larger than
    /// the setting. The previewer opens at once on stand-ins
    /// (`loadingPreview`), so a slow copy is not a key that did nothing; the
    /// copies take their place as they land.
    pub(crate) async fn look_all(self: &Arc<Self>, entries: Vec<FileEntry>) {
        if !self.host.can_quick_look() {
            if let Some(entry) = entries.into_iter().next() {
                self.preview_entry(entry).await;
            }
            return;
        }
        let shown = self.targets(entries).await;
        let largest = shown.iter().map(|entry| entry.size).max();
        let Some(largest) = largest else { return };
        if !self.allowed(largest).await {
            return;
        }
        let Some(files) = self.shelf_or_fail() else { return };
        let stand_ins: Vec<String> =
            shown.iter().filter_map(|entry| files.loading_copy(entry.path.clone())).collect();
        if !stand_ins.is_empty() {
            self.host.quick_look(stand_ins.clone()).await;
        }
        let copies = self.fetch_all(&shown).await;
        if copies.is_empty() {
            // Nothing landed: the stand-ins go, and the problem says why.
            if !stand_ins.is_empty() {
                self.host.quick_look(Vec::new()).await;
            }
        } else if !self.host.quick_look(copies).await
            && let Some(first) = shown.into_iter().next()
        {
            self.preview_entry(first).await;
        }
    }

    /// A copy of each file here, each with its own row while it moves.
    async fn fetch_all(self: &Arc<Self>, shown: &[FileEntry]) -> Vec<String> {
        let mut copies = Vec::new();
        for entry in shown {
            let Some(files) = self.shelf_or_fail() else { break };
            let path = entry.path.clone();
            let fetched = self
                .transfer(&entry.name, Direction::Down, entry.size, |transfer| {
                    files.fetch(path, transfer)
                })
                .await;
            copies.extend(fetched.ok());
        }
        copies
    }

    /// The files `entries` stand for, links followed; folders are not shown.
    async fn targets(self: &Arc<Self>, entries: Vec<FileEntry>) -> Vec<FileEntry> {
        let mut shown = Vec::new();
        for entry in entries {
            shown.extend(self.target(entry).await);
        }
        shown
    }

    /// The file a row stands for: itself, or what a link points at.
    async fn target(self: &Arc<Self>, entry: FileEntry) -> Option<FileEntry> {
        match entry.kind {
            FileKind::File => Some(entry),
            FileKind::Link => {
                let files = self.shelf_or_fail()?;
                match files.stat(entry.path).await {
                    Ok(target) if target.kind == FileKind::File => Some(target),
                    Ok(_) => None,
                    Err(error) => {
                        self.fail(&error);
                        None
                    }
                }
            }
            FileKind::Directory | FileKind::Other => None,
        }
    }

    /// Whether a fetch of `size` bytes may go ahead (`Download 52 MB?`).
    pub(crate) async fn allowed(&self, size: u64) -> bool {
        size <= crate::prefs::ask_above(&*self.host)
            || self.host.confirm(&format!("Download {}?", text::byte_count(size)), "Download").await
    }

    /// Space: closes the previewer when it is open, and otherwise shows
    /// the chosen files in it.
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn toggle_look(self: &Arc<Self>) {
        let chosen = self.chosen();
        let closing = self.host.quick_look(Vec::new());
        self.spawn(|this| {
            Box::pin(async move {
                if !closing.await && !chosen.is_empty() {
                    this.look_all(chosen).await;
                }
            })
        });
    }
}
