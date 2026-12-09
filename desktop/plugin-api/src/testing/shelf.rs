//! A far side in memory: directories, file bodies, and every call recorded.

use std::collections::HashMap;
use std::future::poll_fn;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;

use crate::{BoxFuture, FileEntry, FileKind, FileShelf, Transfer, TransferError};

/// Files where a pretend shell is. Each directory is a listing; a body is
/// what a read or a copy gets. A call is recorded as a line (`list /home`).
#[derive(Default)]
pub struct FakeShelf {
    home: String,
    dirs: Mutex<HashMap<String, Vec<FileEntry>>>,
    browser_paths: Mutex<HashMap<String, String>>,
    bodies: Mutex<HashMap<String, Vec<u8>>>,
    calls: Mutex<Vec<String>>,
    delayed_read: Mutex<Option<(String, Arc<AtomicBool>)>>,
    /// What [`FileShelf::edit`] answers: whether an editor took the file.
    pub edits: AtomicBool,
    /// What [`FileShelf::on_this_machine`] answers.
    pub local: AtomicBool,
    /// A copy that fails with this, once.
    pub failure: Mutex<Option<TransferError>>,
}

fn join(directory: &str, name: &str) -> String {
    format!("{}/{name}", directory.trim_end_matches('/'))
}

fn parent(path: &str) -> String {
    match path.rfind('/') {
        Some(0) | None => "/".into(),
        Some(index) => path[..index].into(),
    }
}

fn last(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

impl FakeShelf {
    /// A far side whose home is an empty directory.
    pub fn new(home: &str) -> Arc<Self> {
        let shelf = Self { home: home.into(), ..Self::default() };
        shelf.dirs.lock().unwrap().insert(home.into(), Vec::new());
        Arc::new(shelf)
    }

    /// Adds `entry` to `directory`'s listing. A directory gets its own, empty.
    pub fn put(&self, directory: &str, entry: FileEntry) {
        let mut dirs = self.dirs.lock().unwrap();
        if entry.kind == FileKind::Directory {
            dirs.entry(entry.path.clone()).or_default();
        }
        dirs.entry(directory.into()).or_default().push(entry);
    }

    /// An entry named `name` in `directory`.
    pub fn entry(directory: &str, name: &str, kind: FileKind, size: u64) -> FileEntry {
        FileEntry { name: name.into(), path: join(directory, name), kind, size, hidden: false }
    }

    pub fn body(&self, path: &str, bytes: &[u8]) {
        self.bodies.lock().unwrap().insert(path.into(), bytes.to_vec());
    }

    /// Gives a native shell path a spelling in the file browser.
    pub fn map_browser_path(&self, native: &str, browser: &str) {
        self.browser_paths.lock().unwrap().insert(native.to_owned(), browser.to_owned());
    }

    /// Takes `directory`'s listing away: listing it fails from now on.
    pub fn forget(&self, directory: &str) {
        self.dirs.lock().unwrap().remove(directory);
    }

    /// A read of `path` waits until `ready` is set.
    pub fn delay_read(&self, path: &str, ready: Arc<AtomicBool>) {
        *self.delayed_read.lock().unwrap() = Some((path.into(), ready));
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    /// Whether anything is listed at `path`.
    pub fn has(&self, path: &str) -> bool {
        self.find(path).is_some()
    }

    fn note(&self, call: impl Into<String>) {
        self.calls.lock().unwrap().push(call.into());
    }

    fn find(&self, path: &str) -> Option<FileEntry> {
        self.dirs.lock().unwrap().values().flatten().find(|entry| entry.path == path).cloned()
    }

    fn take(&self, path: &str) -> Option<FileEntry> {
        let mut dirs = self.dirs.lock().unwrap();
        let listing = dirs.get_mut(&parent(path))?;
        let index = listing.iter().position(|entry| entry.path == path)?;
        Some(listing.remove(index))
    }

    /// A copy's end: the failure set for it, or the whole size reported.
    fn finish(&self, transfer: &Transfer, size: u64) -> Result<(), TransferError> {
        if transfer.is_stopped() {
            return Err(TransferError::Stopped);
        }
        if let Some(failure) = self.failure.lock().unwrap().take() {
            return Err(failure);
        }
        transfer.advance(size);
        Ok(())
    }

    fn size(&self, path: &str) -> u64 {
        self.find(path).map_or(0, |entry| entry.size)
    }
}

impl FileShelf for FakeShelf {
    fn connected(&self) -> bool {
        true
    }

    fn browser_path(&self, path: &str) -> Option<String> {
        self.browser_paths.lock().unwrap().get(path).cloned()
    }

    fn home(&self) -> BoxFuture<Result<String, String>> {
        self.note("home");
        let home = self.home.clone();
        Box::pin(async move { Ok(home) })
    }

    fn list(&self, directory: String) -> BoxFuture<Result<Vec<FileEntry>, String>> {
        self.note(format!("list {directory}"));
        let found = self.dirs.lock().unwrap().get(&directory).cloned();
        Box::pin(async move { found.ok_or_else(|| format!("{directory} does not exist")) })
    }

    fn stat(&self, path: String) -> BoxFuture<Result<FileEntry, String>> {
        self.note(format!("stat {path}"));
        let found = self.find(&path);
        Box::pin(async move { found.ok_or_else(|| format!("{path} does not exist")) })
    }

    fn make_directory(&self, path: String) -> BoxFuture<Result<(), String>> {
        self.note(format!("mkdir {path}"));
        let entry = FileEntry {
            name: last(&path),
            path: path.clone(),
            kind: FileKind::Directory,
            size: 0,
            hidden: false,
        };
        self.put(&parent(&path), entry);
        Box::pin(async { Ok(()) })
    }

    fn rename(&self, from: String, to: String) -> BoxFuture<Result<(), String>> {
        self.note(format!("rename {from} {to}"));
        let result = if self.has(&to) {
            Err(format!("{to} already exists"))
        } else if let Some(entry) = self.take(&from) {
            self.put(&parent(&to), FileEntry { name: last(&to), path: to, ..entry });
            Ok(())
        } else {
            Err(format!("{from} does not exist"))
        };
        Box::pin(async move { result })
    }

    fn remove(
        &self,
        path: String,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<(), TransferError>> {
        self.note(format!("remove {path}"));
        let result = self
            .take(&path)
            .map(|_| {
                transfer.expect(1);
                transfer.advance(1);
            })
            .ok_or_else(|| TransferError::Failed(format!("{path} does not exist")));
        self.dirs.lock().unwrap().retain(|directory, _| {
            directory != &path && !directory.starts_with(&format!("{path}/"))
        });
        Box::pin(async move { result })
    }

    fn save(
        &self,
        path: String,
        directory: String,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<String, TransferError>> {
        self.note(format!("save {path} {directory}"));
        let result =
            self.finish(&transfer, self.size(&path)).map(|()| join(&directory, &last(&path)));
        Box::pin(async move { result })
    }

    fn fetch(
        &self,
        path: String,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<String, TransferError>> {
        self.note(format!("fetch {path}"));
        let result =
            self.finish(&transfer, self.size(&path)).map(|()| join("/previews", &last(&path)));
        Box::pin(async move { result })
    }

    fn loading_copy(&self, path: String) -> Option<String> {
        self.note(format!("loading {path}"));
        Some(join("/loading", &last(&path)))
    }

    fn upload(
        &self,
        source: String,
        path: String,
        replace: bool,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<(), TransferError>> {
        self.note(format!("upload {source} {path}{}", if replace { " replacing" } else { "" }));
        let result = if self.has(&path) && !replace {
            Err(TransferError::Exists)
        } else {
            self.finish(&transfer, 1).map(|()| {
                self.take(&path);
                self.put(
                    &parent(&path),
                    FileEntry {
                        name: last(&path),
                        path,
                        kind: FileKind::File,
                        size: 1,
                        hidden: false,
                    },
                );
            })
        };
        Box::pin(async move { result })
    }

    fn edit(&self, path: String, ask_above: u64) -> BoxFuture<Result<bool, String>> {
        self.note(format!("edit {path} {ask_above}"));
        let edits = self.edits.load(Ordering::SeqCst);
        Box::pin(async move { Ok(edits) })
    }

    fn supports_editing(&self) -> bool {
        self.edits.load(Ordering::SeqCst)
    }

    fn on_this_machine(&self) -> bool {
        self.local.load(Ordering::SeqCst)
    }

    fn read(&self, path: String, limit: u64) -> BoxFuture<Result<Vec<u8>, String>> {
        self.note(format!("read {path} {limit}"));
        let body = self.bodies.lock().unwrap().get(&path).cloned();
        let delay = self
            .delayed_read
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(delayed, _)| delayed == &path)
            .map(|(_, ready)| ready.clone());
        Box::pin(async move {
            if let Some(ready) = delay {
                poll_fn(
                    |_| {
                        if ready.load(Ordering::SeqCst) { Poll::Ready(()) } else { Poll::Pending }
                    },
                )
                .await;
            }
            match body {
                Some(bytes) if bytes.len() as u64 > limit => Err("too large".into()),
                Some(bytes) => Ok(bytes),
                None => Err(format!("{path} does not exist")),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::block_on;

    #[test]
    fn a_taken_name_is_refused_until_replacing_is_asked() {
        let shelf = FakeShelf::new("/home/a");
        shelf.put("/home/a", FakeShelf::entry("/home/a", "a.txt", FileKind::File, 3));
        let transfer = Arc::new(Transfer::new());
        let upload = |replace| {
            block_on(shelf.upload(
                "/tmp/a.txt".into(),
                "/home/a/a.txt".into(),
                replace,
                transfer.clone(),
            ))
        };
        assert_eq!(upload(false), Err(TransferError::Exists));
        assert_eq!(upload(true), Ok(()));
        assert_eq!(block_on(shelf.list("/home/a".into())).unwrap().len(), 1);
    }

    #[test]
    fn a_rename_and_a_removal_change_the_listing() {
        let shelf = FakeShelf::new("/home/a");
        shelf.put("/home/a", FakeShelf::entry("/home/a", "src", FileKind::Directory, 0));
        block_on(shelf.rename("/home/a/src".into(), "/home/a/lib".into())).unwrap();
        assert!(shelf.has("/home/a/lib") && !shelf.has("/home/a/src"));
        block_on(shelf.remove("/home/a/lib".into(), Arc::new(Transfer::new()))).unwrap();
        assert!(block_on(shelf.list("/home/a".into())).unwrap().is_empty());
    }
}
