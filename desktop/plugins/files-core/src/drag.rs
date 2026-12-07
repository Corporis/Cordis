//! A row dragged out of the browser. Into a terminal it is the row's path
//! (`cordis_plugin_draw::DraggedPaths`). Out of the window it can only be
//! a file already on this machine: GPUI hands the platform real paths when
//! the pointer leaves, and has no file promise to fetch after the drop
//! (`FilePromise`). So a drag starts fetching a small file at once, and a
//! drag that leaves the window after that copy landed carries the file.
//!
//! Onto a folder of the same browser — a row, or a crumb above — the rows
//! move there. Only the browser the drag began in takes it: the paths are
//! on its machine, and another tab's browser may show the same path on
//! another one.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cordis_plugin::{FileKind, Transfer};

use crate::model::{Inner, lock};
use crate::paths::{join, parent};

/// The browser the drag in progress began in. A process has one pointer,
/// so one drag: the last browser to start one owns it.
static DRAGGING: AtomicUsize = AtomicUsize::new(0);

/// The most a drag fetches unasked, whatever Confirm Downloads Over says.
const DRAG_FETCH: u64 = 16 * 1000 * 1000;

/// The row being dragged, and its copy here once that has landed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dragged {
    pub path: String,
    pub local: Option<String>,
}

impl Inner {
    /// Rows of this browser start a drag: this browser owns it.
    pub fn owns_drag(self: &Arc<Self>) {
        DRAGGING.store(Arc::as_ptr(self) as usize, Ordering::SeqCst);
    }

    /// Whether the drag in progress began in this browser.
    pub fn drag_is_ours(self: &Arc<Self>) -> bool {
        DRAGGING.load(Ordering::SeqCst) == Arc::as_ptr(self) as usize
    }

    pub fn move_into(self: &Arc<Self>, paths: Vec<String>, folder: String) {
        self.spawn(|this| Box::pin(async move { this.move_into_now(paths, folder).await }));
    }

    /// Moves `paths` into `folder`, each under its own name. One already
    /// there, the folder itself or one it is inside stays put; a name taken
    /// there is refused and said, never replaced, and the rest still move.
    pub async fn move_into_now(self: &Arc<Self>, paths: Vec<String>, folder: String) {
        let moving: Vec<String> = paths
            .into_iter()
            .filter(|path| {
                parent(path) != folder && *path != folder && !folder.starts_with(&join(path, ""))
            })
            .collect();
        if moving.is_empty() {
            return;
        }
        let Some(files) = self.shelf_or_fail() else { return };
        let mut refused = None;
        for path in moving {
            let name = path.rsplit('/').next().unwrap_or_default().to_owned();
            if let Err(error) = files.rename(path, join(&folder, &name)).await {
                refused.get_or_insert(error);
            }
        }
        self.reload_now().await;
        if let Some(error) = refused {
            self.fail(&error);
        }
    }

    pub fn drag_started(self: &Arc<Self>, path: &str) {
        let Some(entry) = lock(&self.state).entry(path) else { return };
        let limit = DRAG_FETCH.min(crate::prefs::ask_above(&*self.host));
        // Each drag fetches afresh: the file may have changed since the last.
        lock(&self.state).dragged = Some(Dragged { path: path.to_owned(), local: None });
        if entry.kind != FileKind::File || entry.size > limit {
            return;
        }
        let Some(files) = self.shelf() else { return };
        if cfg!(windows) && files.on_this_machine() {
            return;
        }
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
    pub fn dragged_paths(&self, path: &str) -> Vec<String> {
        let state = lock(&self.state);
        if !state.selection.contains(path) {
            return vec![path.to_owned()];
        }
        let chosen = state.entries.iter().filter(|entry| state.selection.contains(&entry.path));
        chosen.map(|entry| entry.path.clone()).collect()
    }

    /// The copy of the dragged row on this machine, when it has landed.
    pub fn dragged_copy(&self, path: &str) -> Option<String> {
        let state = lock(&self.state);
        state.dragged.as_ref().filter(|dragged| dragged.path == path)?.local.clone()
    }

    /// What Windows can export as real files. Local items already have
    /// native paths. A remote drag still needs its one prepared copy.
    #[cfg(windows)]
    pub fn external_drag_paths(&self, paths: &[String]) -> Option<Vec<std::path::PathBuf>> {
        let files = self.shelf()?;
        if files.on_this_machine() {
            return paths
                .iter()
                .map(|path| {
                    let native = std::path::PathBuf::from(files.clipboard_path(path));
                    native.is_absolute().then_some(native)
                })
                .collect::<Option<Vec<_>>>()
                .filter(|paths| !paths.is_empty());
        }
        let [path] = paths else { return None };
        let copy = std::path::PathBuf::from(self.dragged_copy(path)?);
        copy.is_absolute().then(|| vec![copy])
    }
}
