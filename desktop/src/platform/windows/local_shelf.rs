//! The Files inspector for a shell on this Windows machine.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Arc;

use cordis_plugin::{BoxFuture, FileEntry, FileKind, FileShelf, Transfer, TransferError};
use serde_json::json;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
    GetLogicalDrives, MOVEFILE_REPLACE_EXISTING, MoveFileExW,
};

use super::wide;
use crate::files_shelf::{FileConnection, READ_AHEAD, download_name, download_names};
use crate::plugin_host::edit::{EditAction, EditUi};

pub(crate) struct LocalShelf {
    connection: FileConnection,
    editor: EditUi,
}

impl LocalShelf {
    pub(crate) fn new(connection: FileConnection, editor: EditUi) -> Self {
        Self { connection, editor }
    }

    fn work<T, E>(
        &self,
        work: impl FnOnce() -> Result<T, E> + Send + 'static,
    ) -> BoxFuture<Result<T, E>>
    where
        T: Send + 'static,
        E: From<String> + Send + 'static,
    {
        let connection = self.connection.clone();
        Box::pin(async move {
            if !connection.connected() {
                return Err("Not connected.".to_owned().into());
            }
            tokio::task::spawn_blocking(work).await.map_err(|error| error.to_string())?
        })
    }
}

impl FileShelf for LocalShelf {
    fn connected(&self) -> bool {
        self.connection.connected()
    }

    fn on_this_machine(&self) -> bool {
        true
    }

    fn home(&self) -> BoxFuture<Result<String, String>> {
        self.work(|| {
            std::env::home_dir()
                .and_then(|path| browser_path(&path))
                .ok_or_else(|| "The Windows home directory could not be found.".to_owned())
        })
    }

    fn browser_path(&self, path: &str) -> Option<String> {
        browser_path(&native_path(path).ok()?)
    }

    fn clipboard_path(&self, path: &str) -> String {
        native_path(path)
            .ok()
            .and_then(|path| display_path(&path))
            .unwrap_or_else(|| path.to_owned())
    }

    fn list(&self, directory: String) -> BoxFuture<Result<Vec<FileEntry>, String>> {
        self.work(move || describe(&directory, list(&directory)))
    }

    fn stat(&self, path: String) -> BoxFuture<Result<FileEntry, String>> {
        self.work(move || describe(&path, stat(&path)))
    }

    fn make_directory(&self, path: String) -> BoxFuture<Result<(), String>> {
        self.work(move || describe(&path, native_path(&path).and_then(fs::create_dir)))
    }

    fn rename(&self, from: String, to: String) -> BoxFuture<Result<(), String>> {
        self.work(move || {
            describe(
                &from,
                native_path(&from).and_then(|from| {
                    let to = native_path(&to)?;
                    move_into_place(&from, &to, false)
                }),
            )
        })
    }

    fn remove(
        &self,
        path: String,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<(), TransferError>> {
        self.work(move || {
            let native = native_path(&path).map_err(|error| transfer_error(&path, error))?;
            remove(&native, &transfer).map_err(|error| match error {
                Removal::Stopped => TransferError::Stopped,
                Removal::Failed(error) => transfer_error(&path, error),
            })
        })
    }

    fn save(
        &self,
        path: String,
        directory: String,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<String, TransferError>> {
        self.work(move || {
            let source = native_path(&path).map_err(|error| transfer_error(&path, error))?;
            let directory = native_path(&directory)
                .and_then(fs::canonicalize)
                .map_err(|error| transfer_error(&directory, error))?;
            let mut staged = stage(&source, &directory, &transfer)?;
            for name in download_names(&download_name(&path)) {
                let destination = directory.join(name);
                match staged.finish(&destination, false, &transfer) {
                    Ok(()) => {
                        return Ok(display_path(&destination)
                            .ok_or_else(|| "This file path cannot be displayed.".to_owned())?);
                    }
                    Err(TransferError::Exists) => {}
                    Err(error) => return Err(error),
                }
            }
            Err(TransferError::Exists)
        })
    }

    fn fetch(
        &self,
        path: String,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<String, TransferError>> {
        // The native previewer reads the document in place. Resolve a link
        // first so it can still open the preview with no-follow semantics.
        self.work(move || {
            check_stop(&transfer)?;
            let source = native_path(&path)
                .and_then(fs::canonicalize)
                .map_err(|error| transfer_error(&path, error))?;
            Ok(display_path(&source)
                .ok_or_else(|| "This file path cannot be displayed.".to_owned())?)
        })
    }

    fn upload(
        &self,
        source: String,
        path: String,
        replace: bool,
        transfer: Arc<Transfer>,
    ) -> BoxFuture<Result<(), TransferError>> {
        self.work(move || {
            let source = native_path(&source).map_err(|error| transfer_error(&source, error))?;
            let target = native_path(&path)
                .and_then(|path| resolved_parent(&path))
                .map_err(|error| transfer_error(&path, error))?;
            let parent =
                target.parent().ok_or_else(|| "Choose a file inside a drive.".to_owned())?;
            check_stop(&transfer)?;
            if let Ok(existing) = fs::symlink_metadata(&target)
                && (!replace || existing.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0)
            {
                return Err(TransferError::Exists);
            }
            stage(&source, parent, &transfer)?.finish(&target, replace, &transfer)
        })
    }

    fn edit(&self, path: String, _: u64) -> BoxFuture<Result<bool, String>> {
        let editor = self.editor.clone();
        let target =
            self.work(move || describe(&path, native_path(&path).and_then(fs::canonicalize)));
        Box::pin(async move {
            let Some(path) = display_path(&target.await?) else { return Ok(false) };
            let reply = editor
                .request(EditAction::Native(json!({
                    "action": "openEditDocument", "path": path
                })))
                .await;
            Ok(reply.is_some_and(|value| value["opened"] == true))
        })
    }

    fn supports_editing(&self) -> bool {
        true
    }

    fn read(&self, path: String, limit: u64) -> BoxFuture<Result<Vec<u8>, String>> {
        self.work(move || {
            let limit = limit.min(READ_AHEAD);
            let mut bytes = Vec::new();
            let file = describe(&path, native_path(&path).and_then(File::open))?;
            describe(&path, file.take(limit + 1).read_to_end(&mut bytes))?;
            if bytes.len() as u64 > limit {
                return Err("too large".to_owned());
            }
            Ok(bytes)
        })
    }
}

/// The browser uses slash-separated paths and a synthetic root for drives.
pub(super) fn native_path(path: &str) -> io::Result<PathBuf> {
    let mut path = super::super::windows_path(path);
    if matches!(path.as_bytes(), [drive, b':'] if drive.is_ascii_alphabetic()) {
        path.push('\\');
    }
    let path = PathBuf::from(path);
    let prefix = path.components().next();
    let drive_or_share = matches!(prefix, Some(Component::Prefix(prefix)) if matches!(
        prefix.kind(), Prefix::Disk(_) | Prefix::UNC(..) | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(..)
    ));
    if !path.is_absolute() || !drive_or_share {
        return Err(io::Error::other("Choose a full Windows file path."));
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(name)
                if name.to_str().is_none_or(|name| {
                    name.contains([':', '\0'])
                        || name.ends_with(['.', ' '])
                        || cordis_plugin::text::windows_device_name(name)
                }) =>
            {
                return Err(io::Error::other("That Windows file path is invalid."));
            }
            component => normalized.push(component.as_os_str()),
        }
    }
    Ok(normalized)
}

fn display_path(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        Some(format!(r"\\{share}"))
    } else {
        Some(text.strip_prefix(r"\\?\").unwrap_or(text).to_owned())
    }
}

fn browser_path(path: &Path) -> Option<String> {
    let text = display_path(path)?.replace('\\', "/");
    let text = text.trim_end_matches('/');
    if text.starts_with("//") { Some(text.to_owned()) } else { Some(format!("/{text}")) }
}

fn drives() -> io::Result<Vec<FileEntry>> {
    // SAFETY: this reads the system's drive bitmask without an output pointer.
    let drives = unsafe { GetLogicalDrives() };
    if drives == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((0..26)
        .filter(|letter| drives & (1 << letter) != 0)
        .map(|letter| {
            let name = format!("{}:", char::from(b'A' + letter));
            FileEntry {
                path: format!("/{name}"),
                name,
                kind: FileKind::Directory,
                size: 0,
                hidden: false,
            }
        })
        .collect())
}

fn list(directory: &str) -> io::Result<Vec<FileEntry>> {
    if directory == "/" {
        return drives();
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(native_path(directory)?)? {
        let entry = entry?;
        let (Ok(name), Some(path)) = (entry.file_name().into_string(), browser_path(&entry.path()))
        else {
            continue;
        };
        match entry.metadata() {
            Ok(metadata) => entries.push(file_entry(name, path, &metadata, true)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

fn stat(raw: &str) -> io::Result<FileEntry> {
    if raw == "/" {
        return Ok(FileEntry {
            name: "This PC".to_owned(),
            path: "/".to_owned(),
            kind: FileKind::Directory,
            size: 0,
            hidden: false,
        });
    }
    let path = native_path(raw)?;
    let display = browser_path(&path)
        .ok_or_else(|| io::Error::other("This file path cannot be displayed."))?;
    let name = display.rsplit('/').next().unwrap_or(&display).to_owned();
    Ok(file_entry(name, display, &fs::metadata(path)?, false))
}

fn file_entry(name: String, path: String, metadata: &Metadata, list_link: bool) -> FileEntry {
    let kind = if list_link && metadata.file_type().is_symlink() {
        FileKind::Link
    } else if metadata.is_dir() {
        FileKind::Directory
    } else if metadata.is_file() {
        FileKind::File
    } else {
        FileKind::Other
    };
    let hidden = metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0;
    FileEntry { name, path, kind, size: metadata.len(), hidden }
}

enum Removal {
    Stopped,
    Failed(io::Error),
}

impl From<io::Error> for Removal {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

/// A directory to walk into: not a link or a junction, which go as themselves.
fn is_walked(path: &Path) -> io::Result<bool> {
    let attributes = fs::symlink_metadata(path)?.file_attributes();
    Ok(attributes & FILE_ATTRIBUTE_DIRECTORY != 0 && attributes & FILE_ATTRIBUTE_REPARSE_POINT == 0)
}

/// One thing gone: a file, a link or a junction, or an emptied directory.
fn remove_one(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.file_attributes() & FILE_ATTRIBUTE_DIRECTORY == 0 {
        fs::remove_file(path)
    } else {
        fs::remove_dir(path)
    }
}

/// How many things [`remove`] takes at `path`, the directory itself included.
fn count(path: &Path) -> io::Result<u64> {
    let mut counted = 0;
    let mut pending = vec![path.to_owned()];
    while let Some(next) = pending.pop() {
        counted += 1;
        if is_walked(&next)? {
            for entry in fs::read_dir(&next)? {
                pending.push(entry?.path());
            }
        }
    }
    Ok(counted)
}

/// Removes `path` and what is under it, counted first so `transfer` says how
/// far it got; links and junctions go as themselves, never followed. A Stop
/// ends the walk; what went stays gone.
fn remove(path: &Path, transfer: &Transfer) -> Result<(), Removal> {
    if path.parent().is_none() {
        return Err(io::Error::other("A drive cannot be removed here.").into());
    }
    transfer.expect(count(path)?);
    let mut removed = 0;
    // Post-order without recursion: a directory is visited once to list it
    // and again, after its children, to remove it.
    let mut pending = vec![(path.to_owned(), false)];
    while let Some((next, listed)) = pending.pop() {
        if transfer.is_stopped() {
            return Err(Removal::Stopped);
        }
        if !listed && is_walked(&next)? {
            pending.push((next.clone(), true));
            for entry in fs::read_dir(&next)? {
                pending.push((entry?.path(), false));
            }
            continue;
        }
        remove_one(&next)?;
        removed += 1;
        transfer.advance(removed);
    }
    Ok(())
}

fn resolved_parent(path: &Path) -> io::Result<PathBuf> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::other("Choose a file or folder inside a drive."));
    };
    Ok(fs::canonicalize(parent)?.join(name))
}

fn move_into_place(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    let from = wide(resolved_parent(from)?);
    let to = wide(resolved_parent(to)?);
    let flags = if replace { MOVEFILE_REPLACE_EXISTING } else { 0 };
    // SAFETY: both paths are absolute and NUL-terminated. Windows applies
    // the replace choice as part of the same rename.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

struct Staged(Option<PathBuf>);

impl Staged {
    fn finish(
        &mut self,
        to: &Path,
        replace: bool,
        transfer: &Transfer,
    ) -> Result<(), TransferError> {
        check_stop(transfer)?;
        let from = self.0.as_ref().expect("a staged copy");
        move_into_place(from, to, replace)
            .map_err(|error| transfer_error(&to.to_string_lossy(), error))?;
        self.0 = None;
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

fn stage(source: &Path, directory: &Path, transfer: &Transfer) -> Result<Staged, TransferError> {
    check_stop(transfer)?;
    let source_error = |error| transfer_error(&source.to_string_lossy(), error);
    let target_error = |error| transfer_error(&directory.to_string_lossy(), error);
    let mut input = File::open(source).map_err(source_error)?;
    let name = directory.join(format!(".cordis-copy-{}", uuid::Uuid::new_v4()));
    let mut staged = Staged(None);
    let mut output =
        OpenOptions::new().create_new(true).write(true).open(&name).map_err(target_error)?;
    staged.0 = Some(name);
    let mut buffer = vec![0; 256 * 1024];
    let mut total = 0;
    loop {
        check_stop(transfer)?;
        let read = input.read(&mut buffer).map_err(source_error)?;
        if read == 0 {
            break;
        }
        output.write_all(&buffer[..read]).map_err(target_error)?;
        total += read as u64;
        transfer.advance(total);
    }
    output.sync_all().map_err(target_error)?;
    Ok(staged)
}

fn check_stop(transfer: &Transfer) -> Result<(), TransferError> {
    if transfer.is_stopped() { Err(TransferError::Stopped) } else { Ok(()) }
}

fn describe<T>(path: &str, result: io::Result<T>) -> Result<T, String> {
    result.map_err(|error| format!("{path}: {error}"))
}

fn transfer_error(path: &str, error: io::Error) -> TransferError {
    match error.kind() {
        io::ErrorKind::AlreadyExists => TransferError::Exists,
        _ => TransferError::Failed(format!("{path}: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("cordis-local-files-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn drive_paths_have_a_browsable_root_and_never_resolve_to_dos_devices() {
        assert_eq!(native_path("/C:/").unwrap(), Path::new(r"C:\"));
        assert_eq!(native_path("/C:/folder/..").unwrap(), Path::new(r"C:\"));
        assert_eq!(browser_path(Path::new(r"C:\")).as_deref(), Some("/C:"));
        assert_eq!(
            browser_path(Path::new(r"\\?\UNC\server\share\file.txt")).as_deref(),
            Some("//server/share/file.txt")
        );
        for invalid in
            ["/", "/C:/NUL.txt", "/C:/folder/.. ", "/C:/doc:stream", r"\\.\PhysicalDrive0"]
        {
            assert!(native_path(invalid).is_err(), "{invalid}");
        }
        assert!(remove(Path::new(r"C:\"), &Transfer::new()).is_err());
        assert!(drives().unwrap().iter().all(|entry| native_path(&entry.path).is_ok()));
    }

    #[test]
    fn windows_hidden_attributes_are_reported_on_real_files_and_directories() {
        use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;

        let scratch = Scratch::new();
        let file = scratch.0.join("desktop.ini");
        let folder = scratch.0.join("AppData");
        fs::write(&file, b"hidden").unwrap();
        fs::create_dir(&folder).unwrap();
        fs::write(scratch.0.join("visible.txt"), b"visible").unwrap();
        for path in [&file, &folder] {
            let name = wide(path);
            // SAFETY: the name is NUL terminated and names a temporary test entry.
            assert_ne!(unsafe { SetFileAttributesW(name.as_ptr(), FILE_ATTRIBUTE_HIDDEN) }, 0);
            assert!(stat(&browser_path(path).unwrap()).unwrap().hidden);
        }
        let entries = list(&browser_path(&scratch.0).unwrap()).unwrap();
        assert_eq!(
            entries.iter().map(|entry| (entry.name.as_str(), entry.hidden)).collect::<Vec<_>>(),
            [("AppData", true), ("desktop.ini", true), ("visible.txt", false)]
        );
    }

    #[tokio::test]
    async fn a_windows_session_browses_and_moves_real_files_through_the_plugin_api() {
        let session = cordis_core::Local::running(
            cordis_core::local_shell::Command::new("cmd.exe").arg("/D").arg("/Q"),
        )
        .open()
        .await
        .unwrap();
        let (live, watch) = tokio::sync::watch::channel(Some(Arc::new(session)));
        let shelf = LocalShelf::new(FileConnection::new(watch), EditUi::closed());
        let shelf: &dyn FileShelf = &shelf;
        let scratch = Scratch::new();
        let path = browser_path(&scratch.0).unwrap();
        let source = scratch.0.join("报告.txt");
        let source_text = browser_path(&source).unwrap();
        fs::write(&source, b"example").unwrap();

        assert!(shelf.connected());
        assert!(shelf.home().await.is_ok());
        assert_eq!(shelf.list(path.clone()).await.unwrap()[0].name, "报告.txt");
        assert_eq!(shelf.stat(source_text.clone()).await.unwrap().size, 7);
        assert_eq!(shelf.read(source_text.clone(), 7).await.unwrap(), b"example");
        assert_eq!(shelf.read(source_text.clone(), 6).await, Err("too large".to_owned()));
        assert_eq!(
            shelf.fetch(source_text.clone(), Arc::new(Transfer::new())).await.unwrap(),
            source.to_str().unwrap(),
        );

        let downloads = format!("{path}/downloads");
        shelf.make_directory(downloads.clone()).await.unwrap();
        let destination = native_path(&downloads).unwrap();
        let save = || shelf.save(source_text.clone(), downloads.clone(), Arc::new(Transfer::new()));
        let (first, second) = tokio::join!(save(), save());
        let mut names = [first.unwrap(), second.unwrap()];
        names.sort();
        assert_ne!(names[0], names[1]);
        assert_eq!(fs::read(destination.join("报告.txt")).unwrap(), b"example");
        assert_eq!(fs::read(destination.join("报告 2.txt")).unwrap(), b"example");

        let target = format!("{downloads}/报告.txt");
        let upload = |replace| {
            shelf.upload(
                source.to_str().unwrap().to_owned(),
                target.clone(),
                replace,
                Arc::new(Transfer::new()),
            )
        };
        fs::write(destination.join("报告.txt"), b"keep me").unwrap();
        assert_eq!(upload(false).await, Err(TransferError::Exists));
        assert_eq!(fs::read(destination.join("报告.txt")).unwrap(), b"keep me");
        upload(true).await.unwrap();
        assert_eq!(fs::read(destination.join("报告.txt")).unwrap(), b"example");

        let renamed = format!("{downloads}/renamed.txt");
        shelf.rename(target, renamed.clone()).await.unwrap();
        assert_eq!(shelf.stat(renamed).await.unwrap().kind, FileKind::File);
        let removal = Arc::new(Transfer::new());
        shelf.remove(downloads, removal.clone()).await.unwrap();
        assert!(!destination.exists());
        // The folder and its two files: counted, then gone one by one.
        assert_eq!((removal.total(), removal.done()), (Some(3), 3));
        assert!(source.exists());
        live.send_replace(None);
        assert!(!shelf.connected());
        assert!(shelf.list(path).await.is_err());
    }

    #[test]
    fn stopping_after_staging_leaves_the_original_in_place() {
        let scratch = Scratch::new();
        let source = scratch.0.join("source.txt");
        let destination = scratch.0.join("document.txt");
        fs::write(&source, b"new").unwrap();
        fs::write(&destination, b"original").unwrap();
        let transfer = Transfer::new();
        let mut staged = stage(&source, &scratch.0, &transfer).unwrap();
        let working = staged.0.clone().unwrap();
        assert_eq!(transfer.done(), 3);
        transfer.stop();
        assert_eq!(staged.finish(&destination, true, &transfer), Err(TransferError::Stopped));
        drop(staged);
        assert!(!working.exists());
        assert_eq!(fs::read(destination).unwrap(), b"original");
    }
}
