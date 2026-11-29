//! Where this host keeps what it keeps, and how a file there is replaced.
//!
//! Everything lives in one folder under the account's application support
//! (`support_dir`), and every file in it is written whole by
//! `write_atomically`: a reader sees the old contents or the new, never part.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The folder's name under application support, shared with the Mac app.
const SUPPORT_FOLDER: &str = "Tether";
/// What a staged write is called until it is renamed over its target.
const STAGED_PREFIX: &str = ".staged-";

/// `Tether` under this account's application support, which the system
/// never empties; `None` when the platform names no such folder.
pub fn support_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| support_dir_in(&dir))
}

fn support_dir_in(data: &Path) -> PathBuf {
    data.join(SUPPORT_FOLDER)
}

/// Replaces `path` with `bytes`, or leaves it as it was.
///
/// The bytes go to a uniquely named file beside `path`, readable by this
/// account alone, which is flushed to disk and renamed over `path`; the
/// directory is then flushed so the rename survives a crash. A failure at
/// any step removes the staged file. The parent directory is made if it is
/// missing.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let staged = parent.join(format!("{STAGED_PREFIX}{}", uuid::Uuid::new_v4()));
    let result = stage(&staged, bytes)
        .and_then(|()| fs::rename(&staged, path))
        .and_then(|()| sync_directory(parent));
    if result.is_err() {
        // The staged file may never have been made, or already be renamed.
        if let Err(error) = fs::remove_file(&staged)
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!("tether-desktop: {} was left behind: {error}", staged.display());
        }
    }
    result
}

/// Moves an unreadable `path` to `<name>.bak`, or to a numbered sibling
/// when an earlier one is still there: that one may be the file worth
/// having. Returns where it went.
pub fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let aside = (0..100)
        .map(|n| if n == 0 { format!("{name}.bak") } else { format!("{name}.{n}.bak") })
        .map(|name| path.with_file_name(name))
        .find(|aside| !aside.exists())
        .ok_or_else(|| io::Error::other(format!("Too many set-aside copies of {name}.")))?;
    fs::rename(path, &aside)?;
    Ok(aside)
}

fn stage(staged: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(staged)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// A rename is durable once its directory is flushed. Windows cannot open a
/// directory as a file, and makes a rename durable itself.
fn sync_directory(directory: &Path) -> io::Result<()> {
    if cfg!(unix) { File::open(directory)?.sync_all() } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        std::env::temp_dir().join(format!("tether-storage-{}", uuid::Uuid::new_v4()))
    }

    fn staged_left(dir: &Path) -> usize {
        fs::read_dir(dir)
            .unwrap()
            .filter(|entry| {
                entry.as_ref().unwrap().file_name().to_string_lossy().starts_with(STAGED_PREFIX)
            })
            .count()
    }

    #[test]
    fn the_support_folder_is_tether_under_application_support() {
        assert_eq!(support_dir_in(Path::new("/data")), Path::new("/data/Tether"));
        if let (Some(data), Some(support)) = (dirs::data_dir(), support_dir()) {
            assert_eq!(support, data.join("Tether"));
        }
    }

    #[test]
    fn a_write_makes_the_folder_replaces_the_file_and_leaves_nothing_staged() {
        let dir = scratch();
        let path = dir.join("nested").join("file.json");
        write_atomically(&path, b"first").unwrap();
        write_atomically(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(staged_left(path.parent().unwrap()), 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_rename_keeps_the_old_contents_and_cleans_up() {
        let dir = scratch();
        // A directory in the target's place: the rename over it fails.
        let path = dir.join("taken");
        fs::create_dir_all(path.join("inside")).unwrap();
        assert!(write_atomically(&path, b"new").is_err());
        assert!(path.join("inside").is_dir());
        assert_eq!(staged_left(&dir), 0);
        fs::remove_dir_all(dir).unwrap();
    }
}
