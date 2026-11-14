//! A row dragged out of the browser. Into a terminal it is the row's path
//! (`tether_plugin::draw::DraggedPaths`). Out of the window it can only be
//! a file already on this machine: GPUI hands the platform real paths when
//! the pointer leaves, and has no file promise to fetch after the drop
//! (`FilePromise`). So a drag starts fetching a small file at once, and a
//! drag that leaves the window after that copy landed carries the file.

use std::sync::Arc;

use tether_plugin::{FileKind, Transfer};

use crate::model::{Inner, lock};

/// The most a drag fetches unasked, whatever Confirm Downloads Over says.
const DRAG_FETCH: u64 = 16 * 1000 * 1000;

/// The row being dragged, and its copy here once that has landed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Dragged {
    pub path: String,
    pub local: Option<String>,
}

impl Inner {
    pub(crate) fn drag_started(self: &Arc<Self>, path: &str) {
        let Some(entry) = lock(&self.state).entry(path) else { return };
        let limit = DRAG_FETCH.min(crate::prefs::ask_above(&*self.host));
        // Each drag fetches afresh: the file may have changed since the last.
        lock(&self.state).dragged = Some(Dragged { path: path.to_owned(), local: None });
        if entry.kind != FileKind::File || entry.size > limit {
            return;
        }
        let Some(files) = self.shelf() else { return };
        let path = path.to_owned();
        self.spawn(|this| {
            Box::pin(async move {
                let fetched = files.fetch(path.clone(), Arc::new(Transfer::new())).await;
                let mut state = lock(&this.state);
                if let (Ok(local), Some(dragged)) = (fetched, state.dragged.as_mut())
                    && dragged.path == path
                {
                    dragged.local = Some(local);
                }
            })
        });
    }

    /// What a drag of `path` carries: every chosen row when it is one of
    /// them (`draggedEntries`), itself otherwise.
    pub(crate) fn dragged_paths(&self, path: &str) -> Vec<String> {
        let state = lock(&self.state);
        if !state.selection.contains(path) {
            return vec![path.to_owned()];
        }
        let chosen = state.entries.iter().filter(|entry| state.selection.contains(&entry.path));
        chosen.map(|entry| entry.path.clone()).collect()
    }

    /// The copy of the dragged row on this machine, when it has landed.
    pub(crate) fn dragged_copy(&self, path: &str) -> Option<String> {
        let state = lock(&self.state);
        state.dragged.as_ref().filter(|dragged| dragged.path == path)?.local.clone()
    }
}
