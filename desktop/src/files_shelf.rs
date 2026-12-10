//! Files where a terminal's shell is running, as a plugin may ask for them.
//!
//! The session is the SDK's. A plugin sees [`FileShelf`] and nothing under it.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cordis_core::files::{Entry as RemoteEntry, Error as FileError, Kind as RemoteKind};
use cordis_core::{CancellationToken, RemoteFiles, TerminalSession};
use cordis_desktop_core::background::{Direction, InFlight};
use cordis_desktop_core::sync::lock;
use cordis_plugin::{BoxFuture, FileEntry, FileKind, FileShelf, Transfer, TransferError};

/// A preview asks for this many bytes at most. The plugin passes its own limit too.
pub(crate) const READ_AHEAD: u64 = 256 * 1024;

/// What a previewer shows while the real copy is on its way (`loadingPreview`).
const LOADING: &str = "Loading preview…";

type OpenFiles = Arc<Mutex<Option<(u64, Arc<RemoteFiles>)>>>;

/// The shelf for `session`, following a redial of the same session.
#[derive(Clone)]
pub(crate) struct FileConnection {
    session: tokio::sync::watch::Receiver<Option<Arc<TerminalSession>>>,
    open: OpenFiles,
    /// The preview being read. The next one ends it.
    preview: Arc<Mutex<Option<CancellationToken>>>,
}

impl FileConnection {
    pub(crate) fn new(session: tokio::sync::watch::Receiver<Option<Arc<TerminalSession>>>) -> Self {
        Self { session, open: Arc::new(Mutex::new(None)), preview: Arc::default() }
    }

    /// A handle whose channel has ended is not handed out again: the next
    /// use opens another on the same lease.
    pub(crate) fn lost(&self, files: &Arc<RemoteFiles>, error: &FileError) {
        if !matches!(error, FileError::Disconnected { .. }) {
            return;
        }
        let mut open = lock(&self.open);
        if open.as_ref().is_some_and(|(_, held)| Arc::ptr_eq(held, files)) {
            *open = None;
        }
    }

    pub(crate) fn connected(&self) -> bool {
        self.session.borrow().as_ref().is_some_and(|session| session.connection().is_some())
    }

    pub(crate) fn disconnected(&self) {
        *lock(&self.open) = None;
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn closed(&self) -> bool {
        self.session.has_changed().is_err()
    }

    pub(crate) async fn files(&self) -> Result<Arc<RemoteFiles>, String> {
        let connection = self
            .session
            .borrow()
            .as_ref()
            .and_then(|session| session.connection())
            .ok_or_else(|| "Not connected.".to_string())?;
        let id = connection.lease_id();
        if let Some((open, files)) = lock(&self.open).clone()
            && open == id
        {
            return Ok(files);
        }
        let files = Arc::new(connection.files().await.map_err(|error| error.to_string())?);
        *lock(&self.open) = Some((id, Arc::clone(&files)));
        Ok(files)
    }
}

#[derive(Clone)]
pub(crate) struct SessionFiles {
    pub(crate) connection: FileConnection,
    /// The terminal's shell is on this machine, and the platform can show
    /// its files in a file manager.
    pub(crate) on_this_machine: bool,
    /// Every copy and removal running, which a phone keeps going while the
    /// app is away (`cordis_desktop_core::background`).
    pub(crate) in_flight: Arc<InFlight>,
    #[cfg(any(target_os = "macos", windows))]
    pub(crate) editor: Option<Arc<crate::file_edit::Editor>>,
}

impl SessionFiles {
    async fn files(&self) -> Result<Arc<RemoteFiles>, String> {
        self.connection.files().await
    }

    fn explain(&self, files: &Arc<RemoteFiles>, error: FileError) -> String {
        self.connection.lost(files, &error);
        error.to_string()
    }

    /// Why a copy did not land, in the contract's words.
    fn refuse(&self, files: &Arc<RemoteFiles>, error: FileError) -> TransferError {
        match error {
            FileError::Exists { .. } => TransferError::Exists,
            FileError::Cancelled => TransferError::Stopped,
            error => TransferError::Failed(self.explain(files, error)),
        }
    }

    /// Copies `path` to `destination`, which was made for it and goes again
    /// if the copy does not land whole.
    async fn copy_down(
        &self,
        files: &Arc<RemoteFiles>,
        path: String,
        destination: PathBuf,
        transfer: Arc<Transfer>,
    ) -> Result<String, TransferError> {
        let text = destination.display().to_string();
        let (progress, cancellation) = reporting(&transfer);
        match files.download(&path, &text, progress, &cancellation).await {
            Ok(_) => Ok(text),
            Err(error) => {
                let _ = fs::remove_file(&destination);
                Err(self.refuse(files, error))
            }
        }
    }
}

/// What a copy tells its [`Transfer`], and how that Transfer's Stop ends it.
pub(crate) fn reporting(
    transfer: &Arc<Transfer>,
) -> (impl Fn(u64) + Send + Sync + Clone + 'static, CancellationToken) {
    let cancellation = CancellationToken::new();
    let stop = cancellation.clone();
    transfer.when_stopped(move || stop.cancel());
    let report = Arc::clone(transfer);
    (move |bytes| report.advance(bytes), cancellation)
}

/// Ends a copy that passes `limit`, whatever size the server reported.
struct Cap {
    limit: u64,
    passed: AtomicBool,
    cancellation: CancellationToken,
}

impl Cap {
    /// Hears the running total after each chunk.
    fn advanced(&self, bytes: u64) {
        if bytes > self.limit {
            self.passed.store(true, Ordering::SeqCst);
            self.cancellation.cancel();
        }
    }
}

impl FileShelf for SessionFiles {
    fn connected(&self) -> bool {
        self.connection.connected()
    }

    fn on_this_machine(&self) -> bool {
        self.on_this_machine
    }

    fn home(&self) -> BoxFuture<Result<String, String>> {
        let this = self.clone();
        Box::pin(async move {
            let files = this.files().await?;
            files.home().await.map_err(|error| this.explain(&files, error))
        })
    }

    fn list(&self, directory: String) -> BoxFuture<Result<Vec<FileEntry>, String>> {
        let this = self.clone();
        Box::pin(async move {
            let files = this.files().await?;
            let listed = files
                .list(&directory, &CancellationToken::new())
                .await
                .map_err(|error| this.explain(&files, error))?;
            Ok(listed.into_iter().map(entry_of).collect())
        })
    }

    fn stat(&self, path: String) -> BoxFuture<Result<FileEntry, String>> {
        let this = self.clone();
        Box::pin(async move {
            let files = this.files().await?;
            Ok(entry_of(files.stat(&path).await.map_err(|error| this.explain(&files, error))?))
        })
    }

    fn make_directory(&self, path: String) -> BoxFuture<Result<(), String>> {
        let this = self.clone();
        Box::pin(async move {
            let files = this.files().await?;
            files.make_directory(&path).await.map_err(|error| this.explain(&files, error))
        })
    }

    fn rename(&self, from: String, to: String) -> BoxFuture<Result<(), String>> {
        let this = self.clone();
        Box::pin(async move {
            let files = this.files().await?;
            files.rename(&from, &to, false).await.map_err(|error| this.explain(&files, error))
        })
    }

    fn remove(
        &self,
        path: String,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<(), TransferError>> {
        let this = self.clone();
        Box::pin(async move {
            let _running = this.in_flight.track(&transfer, Direction::Remove);
            let files = this.files().await?;
            let (progress, cancellation) = reporting(&transfer);
            let removed = match files.lstat(&path).await {
                Ok(entry) if entry.kind == RemoteKind::Directory => {
                    // Counted first, so the row says how far through it is.
                    match files.count_tree(&path, &cancellation).await {
                        Ok(total) => {
                            transfer.expect(total);
                            files
                                .remove_tree_reporting(&path, &cancellation, &progress)
                                .await
                                .map(|_| ())
                        }
                        Err(error) => Err(error),
                    }
                }
                Ok(_) => {
                    transfer.expect(1);
                    files.remove(&path).await.map(|()| progress(1))
                }
                Err(error) => Err(error),
            };
            removed.map_err(|error| this.refuse(&files, error))
        })
    }

    fn save(
        &self,
        path: String,
        directory: String,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<String, TransferError>> {
        let this = self.clone();
        Box::pin(async move {
            let files = this.files().await?;
            // The name is taken before a byte moves, so two downloads of one
            // name cannot land on each other. The copy replaces only that.
            let destination = reserve(Path::new(&directory), &download_name(&path))
                .map_err(|error| error.to_string())?;
            let _running = this.in_flight.track(&transfer, Direction::Down);
            this.copy_down(&files, path, destination, transfer).await
        })
    }

    fn fetch(
        &self,
        path: String,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<String, TransferError>> {
        let this = self.clone();
        Box::pin(async move {
            let files = this.files().await?;
            // A folder of its own keeps the file's name, which is how a
            // previewer knows what it is.
            let (_, folder) =
                crate::cache::folder(crate::cache::PREVIEWS).map_err(|error| error.to_string())?;
            let destination = folder.join(download_name(&path));
            let _running = this.in_flight.track(&transfer, Direction::Down);
            this.copy_down(&files, path, destination, transfer).await
        })
    }

    fn loading_copy(&self, path: String) -> Option<String> {
        // Beside the fetched copies, so a sweep or Clear takes it with them.
        let written = crate::cache::folder(crate::cache::PREVIEWS).and_then(|(_, folder)| {
            let copy = folder.join(download_name(&path));
            fs::write(&copy, LOADING).map(|()| copy)
        });
        match written {
            Ok(copy) => Some(copy.display().to_string()),
            Err(error) => {
                eprintln!("cordis-desktop: files: a preview's stand-in: {error}");
                None
            }
        }
    }

    fn upload(
        &self,
        source: String,
        path: String,
        replace: bool,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<(), TransferError>> {
        let this = self.clone();
        Box::pin(async move {
            let _running = this.in_flight.track(&transfer, Direction::Up);
            let files = this.files().await?;
            let (progress, cancellation) = reporting(&transfer);
            files
                .upload(&source, &path, replace, progress, &cancellation)
                .await
                .map(|_| ())
                .map_err(|error| this.refuse(&files, error))
        })
    }

    #[cfg(any(target_os = "macos", windows))]
    fn edit(&self, path: String, ask_above: u64) -> BoxFuture<Result<bool, String>> {
        let editor = self.editor.clone();
        let connection = self.connection.clone();
        Box::pin(async move {
            let Some(editor) = editor else { return Ok(false) };
            editor.edit(connection.files().await?, path, ask_above).await
        })
    }

    #[cfg(any(target_os = "macos", windows))]
    fn supports_editing(&self) -> bool {
        self.editor.is_some()
    }

    #[cfg(any(target_os = "macos", windows))]
    fn editing_problem(&self) -> Option<String> {
        self.editor.as_ref()?.problem()
    }

    fn read(&self, path: String, limit: u64) -> BoxFuture<Result<Vec<u8>, String>> {
        let this = self.clone();
        let limit = limit.min(READ_AHEAD);
        let cancellation = CancellationToken::new();
        if let Some(earlier) = lock(&self.connection.preview).replace(cancellation.clone()) {
            earlier.cancel();
        }
        Box::pin(async move {
            let files = this.files().await?;
            let entry = files.stat(&path).await.map_err(|error| this.explain(&files, error))?;
            if entry.size > limit {
                return Err("too large".into());
            }
            let (_, folder) =
                crate::cache::folder(crate::cache::PREVIEWS).map_err(|error| error.to_string())?;
            let destination = folder.join("read");
            // The size was the server's word. The copy ends with the chunk
            // that passes the limit, whatever that word was.
            let cap = Arc::new(Cap {
                limit,
                passed: AtomicBool::new(false),
                cancellation: cancellation.clone(),
            });
            let report = Arc::clone(&cap);
            let copied = files
                .download(
                    &path,
                    &destination.display().to_string(),
                    move |bytes| report.advanced(bytes),
                    &cancellation,
                )
                .await;
            let bytes = match copied {
                Ok(_) => read_within(&destination, limit),
                Err(FileError::Cancelled) if cap.passed.load(Ordering::SeqCst) => {
                    Err("too large".into())
                }
                Err(error) => Err(this.explain(&files, error)),
            };
            let _ = fs::remove_dir_all(&folder);
            bytes
        })
    }
}

fn entry_of(entry: RemoteEntry) -> FileEntry {
    FileEntry {
        hidden: false,
        name: entry.name,
        path: entry.path,
        kind: match entry.kind {
            RemoteKind::File => FileKind::File,
            RemoteKind::Directory => FileKind::Directory,
            RemoteKind::Link => FileKind::Link,
            RemoteKind::Other => FileKind::Other,
        },
        size: entry.size,
    }
}

/// The last component of a server's path, kept as one file name on this
/// machine (`cordis_plugin::text::file_name`).
pub(crate) fn download_name(remote: &str) -> String {
    cordis_plugin::text::file_name(remote.rsplit(['/', '\\']).next().unwrap_or(remote))
}

/// Takes `name` in `directory`, or the first of `name 2`, `name 3`… that is
/// free, by creating it: whoever asks next is given another.
pub(crate) fn download_names(name: &str) -> impl Iterator<Item = String> {
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or(name);
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| format!(".{ext}"))
        .unwrap_or_default();
    let last = format!("{stem}-{}{extension}", uuid::Uuid::new_v4());
    let numbered = (2..10_000).map(move |number| format!("{stem} {number}{extension}"));
    std::iter::once(name.to_owned()).chain(numbered).chain([last])
}

fn reserve(directory: &Path, name: &str) -> io::Result<PathBuf> {
    for candidate in download_names(name) {
        let candidate = directory.join(candidate);
        match OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

/// The bytes of every file under `directory`. A link is not followed, and
/// one that is missing takes nothing.
pub(crate) fn directory_bytes(directory: &Path) -> u64 {
    fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => directory_bytes(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |file| file.len()),
            _ => 0,
        })
        .sum()
}

/// The copy's bytes, closed to other accounts first, and no more than `limit`.
fn read_within(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|error| error.to_string())?;
    }
    if fs::metadata(path).map_err(|error| error.to_string())?.len() > limit {
        return Err("too large".into());
    }
    fs::read(path).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let path = std::env::temp_dir().join(format!("cordis-shelf-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn two_downloads_of_one_name_are_given_two_names() {
        let directory = scratch();
        let first = reserve(&directory, "plot.png").unwrap();
        let second = reserve(&directory, "plot.png").unwrap();
        let third = reserve(&directory, "plot.png").unwrap();
        assert_eq!(first, directory.join("plot.png"));
        assert_eq!(second, directory.join("plot 2.png"));
        assert_eq!(third, directory.join("plot 3.png"));
        assert!(first.is_file() && second.is_file() && third.is_file());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_download_name_drops_direction_overrides() {
        assert_eq!(download_name("/srv/invoice\u{202E}fdp.exe"), "invoicefdp.exe");
        assert_eq!(download_name("a\u{2066}b\u{2069}\u{200E}.txt"), "ab.txt");
        assert_eq!(download_name("/srv/line\nbreak"), "line\u{FFFD}break");
        assert_eq!(download_name("/srv/\u{202E}"), cordis_plugin::text::FALLBACK_FILE_NAME);
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_is_closed_to_others_before_it_is_read_and_read_within_its_limit() {
        use std::os::unix::fs::PermissionsExt;
        let directory = scratch();
        let copy = directory.join("copy");
        fs::write(&copy, b"preview").unwrap();
        fs::set_permissions(&copy, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(read_within(&copy, 7).unwrap(), b"preview");
        assert_eq!(fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(read_within(&copy, 6), Err("too large".into()));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_directory_takes_what_its_files_do_and_a_missing_one_nothing() {
        let root = scratch();
        assert_eq!(directory_bytes(&root), 0);
        assert_eq!(directory_bytes(&root.join("missing")), 0);
        fs::write(root.join("one"), b"12345").unwrap();
        fs::create_dir_all(root.join("host/deeper")).unwrap();
        fs::write(root.join("host/two"), b"123").unwrap();
        fs::write(root.join("host/deeper/three"), b"12").unwrap();
        assert_eq!(directory_bytes(&root), 10);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_not_measured_or_followed() {
        let (root, outside) = (scratch(), scratch());
        fs::write(outside.join("kept"), b"123456").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("folder")).unwrap();
        std::os::unix::fs::symlink(outside.join("kept"), root.join("file")).unwrap();
        assert_eq!(directory_bytes(&root), 0);
        assert_eq!(fs::read(outside.join("kept")).unwrap(), b"123456");
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn a_copy_reports_to_its_transfer_and_its_stop_ends_the_copy() {
        let transfer = Arc::new(Transfer::new());
        let (progress, cancellation) = reporting(&transfer);
        progress(40);
        assert_eq!(transfer.done(), 40);
        assert!(!cancellation.is_cancelled());
        transfer.stop();
        assert!(cancellation.is_cancelled());
        // A Stop before the copy started ends it as it starts.
        let (_, early) = reporting(&transfer);
        assert!(early.is_cancelled());
    }

    #[test]
    fn a_copy_that_passes_the_limit_is_ended() {
        let cancellation = CancellationToken::new();
        let cap =
            Cap { limit: 10, passed: AtomicBool::new(false), cancellation: cancellation.clone() };
        cap.advanced(10);
        assert!(!cancellation.is_cancelled());
        cap.advanced(11);
        assert!(cancellation.is_cancelled() && cap.passed.load(Ordering::SeqCst));
    }
}
