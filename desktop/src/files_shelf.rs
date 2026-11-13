//! Files where a terminal's shell is running, as a plugin may ask for them.
//!
//! The session is the SDK's. A plugin sees [`FileShelf`] and nothing under it.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};

use tether_desktop::sync::lock;
use tether_ffi::{
    CancellationToken, FileEntry as RemoteEntry, FileError, FileKind as RemoteKind, RemoteFiles,
    Session, TransferProgress,
};
use tether_plugin::{BoxFuture, FileEntry, FileKind, FileShelf, Transfer, TransferError};

/// A preview asks for this many bytes at most. The plugin passes its own limit too.
const READ_AHEAD: u64 = 256 * 1024;

/// What a previewer shows while the real copy is on its way (`loadingPreview`).
const LOADING: &str = "Loading preview…";

type OpenFiles = Arc<Mutex<Option<(u64, Arc<RemoteFiles>)>>>;

/// The shelf for `session`, following a redial of the same session.
#[derive(Clone)]
pub(crate) struct FileConnection {
    session: tokio::sync::watch::Receiver<Option<Arc<Session>>>,
    open: OpenFiles,
    /// The preview being read. The next one ends it.
    preview: Arc<Mutex<Option<Arc<CancellationToken>>>>,
}

impl FileConnection {
    pub(crate) fn new(session: tokio::sync::watch::Receiver<Option<Arc<Session>>>) -> Self {
        if !SWEPT.is_completed() {
            // What an earlier run left behind goes as this one starts, off the thread that draws.
            std::thread::spawn(|| _ = previews());
        }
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

    #[cfg(target_os = "macos")]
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
        let files =
            connection.files(CancellationToken::new()).await.map_err(|error| error.to_string())?;
        *lock(&self.open) = Some((id, Arc::clone(&files)));
        Ok(files)
    }
}

#[derive(Clone)]
pub(crate) struct SessionFiles {
    pub(crate) connection: FileConnection,
    #[cfg(target_os = "macos")]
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
        match files.download(path, text.clone(), Some(progress), cancellation).await {
            Ok(_) => Ok(text),
            Err(error) => {
                let _ = fs::remove_file(&destination);
                Err(self.refuse(files, error))
            }
        }
    }
}

/// What a copy tells its [`Transfer`], and how that Transfer's Stop ends it.
struct Report(Arc<Transfer>);

impl TransferProgress for Report {
    fn advanced(&self, bytes: u64) {
        self.0.advance(bytes);
    }
}

fn reporting(transfer: &Arc<Transfer>) -> (Arc<dyn TransferProgress>, Arc<CancellationToken>) {
    let cancellation = CancellationToken::new();
    let stop = Arc::clone(&cancellation);
    transfer.when_stopped(move || stop.cancel());
    (Arc::new(Report(Arc::clone(transfer))), cancellation)
}

/// Ends a copy that passes `limit`, whatever size the server reported.
struct Cap {
    limit: u64,
    passed: AtomicBool,
    cancellation: Arc<CancellationToken>,
}

impl TransferProgress for Cap {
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
                .list(directory, CancellationToken::new())
                .await
                .map_err(|error| this.explain(&files, error))?;
            Ok(listed.into_iter().map(entry_of).collect())
        })
    }

    fn stat(&self, path: String) -> BoxFuture<Result<FileEntry, String>> {
        let this = self.clone();
        Box::pin(async move {
            let files = this.files().await?;
            Ok(entry_of(files.stat(path).await.map_err(|error| this.explain(&files, error))?))
        })
    }

    fn make_directory(&self, path: String) -> BoxFuture<Result<(), String>> {
        let this = self.clone();
        Box::pin(async move {
            let files = this.files().await?;
            files.make_directory(path).await.map_err(|error| this.explain(&files, error))
        })
    }

    fn rename(&self, from: String, to: String) -> BoxFuture<Result<(), String>> {
        let this = self.clone();
        Box::pin(async move {
            let files = this.files().await?;
            files.rename(from, to, false).await.map_err(|error| this.explain(&files, error))
        })
    }

    fn remove(&self, path: String) -> BoxFuture<Result<(), String>> {
        let this = self.clone();
        Box::pin(async move {
            let files = this.files().await?;
            let removed = match files.lstat(path.clone()).await {
                Ok(entry) if entry.kind == RemoteKind::Directory => {
                    files.remove_tree(path, CancellationToken::new()).await.map(|_| ())
                }
                Ok(_) => files.remove(path).await,
                Err(error) => Err(error),
            };
            removed.map_err(|error| this.explain(&files, error))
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
            let folder = previews()
                .and_then(|root| private_directory(&root, &[&uuid::Uuid::new_v4().to_string()]))
                .map_err(|error| error.to_string())?;
            let destination = folder.join(download_name(&path));
            this.copy_down(&files, path, destination, transfer).await
        })
    }

    fn loading_copy(&self, path: String) -> Option<String> {
        // Beside the fetched copies, so a launch or Clear sweeps it with them.
        let written = previews()
            .and_then(|root| private_directory(&root, &[&uuid::Uuid::new_v4().to_string()]))
            .and_then(|folder| {
                let copy = folder.join(download_name(&path));
                fs::write(&copy, LOADING).map(|()| copy)
            });
        match written {
            Ok(copy) => Some(copy.display().to_string()),
            Err(error) => {
                eprintln!("tether-desktop: files: a preview's stand-in: {error}");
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
            let files = this.files().await?;
            let (progress, cancellation) = reporting(&transfer);
            files
                .upload(source, path, replace, Some(progress), cancellation)
                .await
                .map(|_| ())
                .map_err(|error| this.refuse(&files, error))
        })
    }

    #[cfg(target_os = "macos")]
    fn edit(&self, path: String, ask_above: u64) -> BoxFuture<Result<bool, String>> {
        let editor = self.editor.clone();
        let connection = self.connection.clone();
        Box::pin(async move {
            let Some(editor) = editor else { return Ok(false) };
            editor.edit(connection.files().await?, path, ask_above).await
        })
    }

    #[cfg(target_os = "macos")]
    fn supports_editing(&self) -> bool {
        self.editor.is_some()
    }

    #[cfg(target_os = "macos")]
    fn editing_problem(&self) -> Option<String> {
        self.editor.as_ref()?.problem()
    }

    fn read(&self, path: String, limit: u64) -> BoxFuture<Result<Vec<u8>, String>> {
        let this = self.clone();
        let limit = limit.min(READ_AHEAD);
        let cancellation = CancellationToken::new();
        if let Some(earlier) = lock(&self.connection.preview).replace(Arc::clone(&cancellation)) {
            earlier.cancel();
        }
        Box::pin(async move {
            let files = this.files().await?;
            let entry =
                files.stat(path.clone()).await.map_err(|error| this.explain(&files, error))?;
            if entry.size > limit {
                return Err("too large".into());
            }
            let destination = previews()
                .map_err(|error| error.to_string())?
                .join(uuid::Uuid::new_v4().to_string());
            // The size was the server's word. The copy ends with the chunk
            // that passes the limit, whatever that word was.
            let cap = Arc::new(Cap {
                limit,
                passed: AtomicBool::new(false),
                cancellation: Arc::clone(&cancellation),
            });
            let copied = files
                .download(
                    path,
                    destination.display().to_string(),
                    Some(cap.clone() as Arc<dyn TransferProgress>),
                    cancellation,
                )
                .await;
            let bytes = match copied {
                Ok(_) => read_within(&destination, limit),
                Err(FileError::Cancelled) if cap.passed.load(Ordering::SeqCst) => {
                    Err("too large".into())
                }
                Err(error) => Err(this.explain(&files, error)),
            };
            let _ = fs::remove_file(&destination);
            bytes
        })
    }
}

fn entry_of(entry: RemoteEntry) -> FileEntry {
    FileEntry {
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
/// machine (`tether_plugin::text::file_name`).
pub(crate) fn download_name(remote: &str) -> String {
    tether_plugin::text::file_name(remote.rsplit(['/', '\\']).next().unwrap_or(remote))
}

/// Takes `name` in `directory`, or the first of `name 2`, `name 3`… that is
/// free, by creating it: whoever asks next is given another.
fn reserve(directory: &Path, name: &str) -> io::Result<PathBuf> {
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or(name);
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| format!(".{ext}"))
        .unwrap_or_default();
    let numbered = (2..10_000).map(|number| format!("{stem} {number}{extension}"));
    let last = format!("{stem}-{}{extension}", uuid::Uuid::new_v4());
    for candidate in std::iter::once(name.to_owned()).chain(numbered).chain([last]) {
        let candidate = directory.join(candidate);
        match OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

static SWEPT: Once = Once::new();

/// This account's own temporary directory. On a Mac that is the per-user one
/// the system makes, whatever `TMPDIR` says: never the shared `/tmp`.
const PREVIEWS: [&str; 2] = ["Previews", "GPUI"];

/// Under this account's temporary directory, ours.
fn preview_root() -> io::Result<PathBuf> {
    Ok(crate::platform::account_temporary()?.join("Tether"))
}

/// Where a preview is copied to before it is read: closed to every other
/// account, and emptied once a run of what an earlier run left.
pub(crate) fn previews() -> io::Result<PathBuf> {
    let directory = private_directory(&preview_root()?, &PREVIEWS)?;
    SWEPT.call_once(|| {
        // Nothing this run fetched is here yet: what is, an earlier run left.
        empty(&directory);
        // Earlier builds wrote previews straight into the temporary directory.
        sweep(&std::env::temp_dir(), "tether-preview-");
    });
    Ok(directory)
}

/// Where the previews are, made or not: what Settings ▸ Files shows.
pub(crate) fn preview_location() -> io::Result<PathBuf> {
    Ok(PREVIEWS.iter().fold(preview_root()?, |directory, part| directory.join(part)))
}

/// What the previews take on disk. Walks the directory: not for the window's thread.
pub(crate) fn preview_bytes() -> u64 {
    preview_location().map_or(0, |directory| directory_bytes(&directory))
}

/// Every preview, gone: what Clear in Settings ▸ Files does. Anything here
/// can be fetched again, so nothing is asked first. Edit copies are elsewhere.
pub(crate) fn clear_previews() {
    if let Ok(directory) = preview_location() {
        empty(&directory);
    }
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

/// Removes everything in `directory` and leaves it, closed as it was.
fn empty(directory: &Path) {
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        let _ = match entry.file_type() {
            Ok(kind) if kind.is_dir() => fs::remove_dir_all(entry.path()),
            _ => fs::remove_file(entry.path()),
        };
    }
}

/// `root` and each of `parts` under it, made if missing and closed to others.
fn private_directory(root: &Path, parts: &[&str]) -> io::Result<PathBuf> {
    let mut directory = root.to_owned();
    for part in std::iter::once(None).chain(parts.iter().map(Some)) {
        if let Some(part) = part {
            directory.push(part);
        }
        match fs::create_dir(&directory) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        // Not through a link someone else could have left under this name.
        if !fs::symlink_metadata(&directory)?.is_dir() {
            return Err(io::Error::other("The preview directory is not a directory."));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(directory)
}

/// Removes the files in `directory` whose names start with `prefix`.
fn sweep(directory: &Path, prefix: &str) {
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(prefix)
            && entry.file_type().is_ok_and(|kind| kind.is_file())
        {
            let _ = fs::remove_file(entry.path());
        }
    }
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
        let path = std::env::temp_dir().join(format!("tether-shelf-test-{}", uuid::Uuid::new_v4()));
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
        assert_eq!(download_name("/srv/\u{202E}"), tether_plugin::text::FALLBACK_FILE_NAME);
    }

    #[cfg(unix)]
    #[test]
    fn the_preview_directory_is_closed_to_others_and_swept_of_leftovers() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch().join("Tether");
        let directory = private_directory(&root, &["Previews", "GPUI"]).unwrap();
        assert_eq!(directory, root.join("Previews/GPUI"));
        for made in [&root, &root.join("Previews"), &directory] {
            assert_eq!(fs::metadata(made).unwrap().permissions().mode() & 0o777, 0o700);
        }
        // One already there and open to others is closed.
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        private_directory(&root, &["Previews", "GPUI"]).unwrap();
        assert_eq!(fs::metadata(&directory).unwrap().permissions().mode() & 0o777, 0o700);

        let copy = directory.join("left-behind");
        fs::write(&copy, b"preview").unwrap();
        fs::set_permissions(&copy, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(read_within(&copy, 7).unwrap(), b"preview");
        assert_eq!(fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(read_within(&copy, 6), Err("too large".into()));
        sweep(&directory, "");
        assert!(!copy.exists() && directory.is_dir());
        fs::remove_dir_all(root.parent().unwrap()).unwrap();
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
        empty(&root);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        assert_eq!(fs::read(outside.join("kept")).unwrap(), b"123456");
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn clearing_empties_the_previews_and_nothing_beside_them() {
        let root = scratch();
        let directory = private_directory(&root.join("Tether"), &PREVIEWS).unwrap();
        let beside = root.join("Tether/Editing GPUI");
        fs::create_dir(&beside).unwrap();
        fs::write(beside.join("unsent"), b"edit").unwrap();
        fs::write(directory.join("preview"), b"preview").unwrap();
        fs::create_dir(directory.join("host")).unwrap();
        fs::write(directory.join("host/preview"), b"preview").unwrap();
        assert_eq!(directory_bytes(&directory), 14);
        empty(&directory);
        assert_eq!(directory_bytes(&directory), 0);
        assert!(directory.is_dir());
        assert_eq!(fs::read(beside.join("unsent")).unwrap(), b"edit");
        empty(&root.join("missing"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_previews_shown_are_the_ones_made() {
        let shown = preview_location().unwrap();
        assert!(shown.ends_with("Tether/Previews/GPUI"));
        assert_eq!(shown, PREVIEWS.iter().fold(preview_root().unwrap(), |d, part| d.join(part)));
        let root = scratch();
        let made = private_directory(&root, &PREVIEWS).unwrap();
        assert_eq!(
            made.strip_prefix(&root).unwrap(),
            shown.strip_prefix(preview_root().unwrap()).unwrap()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_copy_reports_to_its_transfer_and_its_stop_ends_the_copy() {
        let transfer = Arc::new(Transfer::new());
        let (progress, cancellation) = reporting(&transfer);
        progress.advanced(40);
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
        let cap = Cap {
            limit: 10,
            passed: AtomicBool::new(false),
            cancellation: Arc::clone(&cancellation),
        };
        cap.advanced(10);
        assert!(!cancellation.is_cancelled());
        cap.advanced(11);
        assert!(cancellation.is_cancelled() && cap.passed.load(Ordering::SeqCst));
    }
}
