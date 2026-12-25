//! Downloads (`FilesTab.save`): a file into a local folder under a name not
//! taken there, and a folder with everything in it.
//!
//! A listing is the far side's data. Each name in it is cleaned into one
//! component (`text::file_name`), a link inside a folder is not followed —
//! it is not the thing it names — and a tree that names a new directory
//! forever stops at a depth.

use std::collections::HashSet;
use std::future::Future;
use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use cordis_plugin::{FileEntry, FileKind, text};

use crate::model::Inner;
use crate::paths::numbered;
use crate::transfers::Direction;

/// How deep a downloaded folder may go.
const DEPTH: usize = 64;
/// The most numbered names tried for one new folder.
const NAMES: u32 = 10_000;

/// One entry's download: where it landed here, when it did.
type Saving<'a> = Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>>;

/// Makes the local folder `name` in `parent`, or the first free `name 2`…,
/// never one that was there already. The path it made.
pub fn fresh_directory(parent: &str, name: &str) -> io::Result<String> {
    let name = text::file_name(name);
    let candidates = std::iter::once(name.clone()).chain((2..NAMES).map(|n| numbered(&name, n)));
    for candidate in candidates {
        let path = Path::new(parent).join(candidate);
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(path.display().to_string()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("No free name for “{name}”.")))
}

impl Inner {
    /// Copies `entries` into the local `folder`, and shows the first that landed.
    pub async fn save_into(self: &Arc<Self>, entries: Vec<FileEntry>, folder: String) {
        let mut seen = HashSet::new();
        let mut first = None;
        let (pending, repeated) = self.transfers.reserve(entries, &folder);
        if repeated {
            self.tick();
            self.host.refresh();
        }
        for (entry, download) in pending {
            let saved = self.save_entry(entry, folder.clone(), download.id, 0, &mut seen).await;
            first = first.or(saved);
        }
        if let Some(local) = first {
            self.host.reveal_file(local).await;
        }
    }

    /// One file or folder. A path already saved in this download is skipped,
    /// so a listing that repeats itself cannot walk twice.
    fn save_entry<'a>(
        self: &'a Arc<Self>,
        entry: FileEntry,
        into: String,
        download: u64,
        depth: usize,
        seen: &'a mut HashSet<String>,
    ) -> Saving<'a> {
        Box::pin(async move {
            if !seen.insert(entry.path.clone()) {
                return None;
            }
            match entry.kind {
                FileKind::Directory => self.save_folder(entry, into, download, depth, seen).await,
                FileKind::File => self.save_file(entry, into, download).await,
                // Chosen itself, a link is what it points at; inside a folder it is skipped.
                FileKind::Link if depth == 0 => self.save_file(entry, into, download).await,
                FileKind::Link | FileKind::Other => None,
            }
        })
    }

    async fn save_folder(
        self: &Arc<Self>,
        entry: FileEntry,
        into: String,
        download: u64,
        depth: usize,
        seen: &mut HashSet<String>,
    ) -> Option<String> {
        if depth >= DEPTH {
            self.fail(&format!("“{}” is too deep to download.", text::display(&entry.name)));
            return None;
        }
        let files = self.shelf_or_fail()?;
        let target = fresh_directory(&into, &entry.name)
            .map_err(|error| self.fail(&error.to_string()))
            .ok()?;
        // A folder that will not list is kept as far as it got, and says why.
        match files.list(entry.path).await {
            Ok(children) => {
                for child in children {
                    self.save_entry(child, target.clone(), download, depth + 1, seen).await;
                }
            }
            Err(error) => self.fail(&error),
        }
        Some(target)
    }

    async fn save_file(
        self: &Arc<Self>,
        entry: FileEntry,
        folder: String,
        download: u64,
    ) -> Option<String> {
        let files = self.shelf_or_fail()?;
        let path = entry.path.clone();
        self.transfer(&entry.name, Direction::Down, entry.size, Some(download), |transfer| {
            files.save(path, folder, transfer)
        })
        .await
        .ok()
    }
}
