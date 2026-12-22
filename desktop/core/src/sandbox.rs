//! Whether this Mac app runs in the App Sandbox, and what a sandboxed
//! Cordis left behind when the one that replaces it does not.
//!
//! The same program ships both ways (Decisions/0041): the App Store's copy
//! is sandboxed, the one installed from a disk image is not. The signature
//! decides, so it is asked at run time and never compiled in.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// What the App Sandbox sets in a sandboxed app's environment.
const CONTAINER: &str = "APP_SANDBOX_CONTAINER_ID";

/// Whether the App Sandbox holds this process. Only a Mac's app can be out
/// of one: a phone's always is in its own, and is asked nothing here.
pub fn active() -> bool {
    cfg!(target_os = "macos") && std::env::var_os(CONTAINER).is_some()
}

/// The home folder the sandbox gives the app `bundle`, under the person's.
pub fn container(home: &Path, bundle: &str) -> PathBuf {
    home.join("Library/Containers").join(bundle).join("Data")
}

/// Copies the support folder a sandboxed Cordis kept, `from`, to `to`, and
/// says whether it did. Nothing is done when `to` is there already, since
/// it is then the one in use, or when there is no `from`.
///
/// A copy, not a move: the App Store's Cordis, opened again, still finds
/// its own. It is made beside `to` and renamed into place whole, so a copy
/// that failed is tried again at the next launch.
pub fn adopt(from: &Path, to: &Path) -> io::Result<bool> {
    if to.try_exists()? || !from.try_exists()? {
        return Ok(false);
    }
    let parent = to.parent().ok_or_else(|| io::Error::other("The folder has no parent."))?;
    fs::create_dir_all(parent)?;
    let staged = parent.join(format!(".cordis-adopting-{}", uuid::Uuid::new_v4()));
    let copied = copy(from, &staged).and_then(|()| fs::rename(&staged, to));
    if let Err(error) = copied {
        if let Err(left) = fs::remove_dir_all(&staged)
            && left.kind() != io::ErrorKind::NotFound
        {
            eprintln!("cordis-desktop: {} was left behind: {left}", staged.display());
        }
        return Err(error);
    }
    Ok(true)
}

/// `from` and all it holds, with each one's permissions. A link is left
/// out: Cordis makes none there, and one could lead back into the container.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (kind, target) = (entry.file_type()?, to.join(entry.file_name()));
        if kind.is_dir() {
            copy(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
        }
    }
    fs::set_permissions(to, fs::metadata(from)?.permissions())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        std::env::temp_dir().join(format!("cordis-sandbox-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn the_container_is_the_bundles_under_the_persons_library() {
        assert_eq!(
            container(Path::new("/Users/ada"), "Roy-Kid.Cordis"),
            Path::new("/Users/ada/Library/Containers/Roy-Kid.Cordis/Data")
        );
    }

    #[test]
    fn a_sandboxed_apps_folder_is_copied_whole_and_once() {
        let dir = scratch();
        let (from, to) = (dir.join("container/Cordis"), dir.join("support/Cordis"));
        fs::create_dir_all(from.join("Plugins/one")).unwrap();
        fs::write(from.join("identity.sqlite"), b"hosts").unwrap();
        fs::write(from.join("Plugins/one/manifest.json"), b"{}").unwrap();

        assert!(adopt(&from, &to).unwrap());
        assert_eq!(fs::read(to.join("identity.sqlite")).unwrap(), b"hosts");
        assert_eq!(fs::read(to.join("Plugins/one/manifest.json")).unwrap(), b"{}");
        assert!(from.join("identity.sqlite").exists(), "the sandboxed app keeps its own");

        // What is in use since is never written over.
        fs::write(to.join("identity.sqlite"), b"newer").unwrap();
        assert!(!adopt(&from, &to).unwrap());
        assert_eq!(fs::read(to.join("identity.sqlite")).unwrap(), b"newer");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_to_adopt_makes_nothing() {
        let dir = scratch();
        let to = dir.join("support/Cordis");
        assert!(!adopt(&dir.join("absent"), &to).unwrap());
        assert!(!to.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_that_failed_leaves_nothing_and_can_be_tried_again() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch();
        let (from, to) = (dir.join("container/Cordis"), dir.join("support/Cordis"));
        fs::create_dir_all(&from).unwrap();
        let closed = from.join("closed");
        fs::write(&closed, b"x").unwrap();
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
        // An account that reads everything (root, in a container) cannot fail.
        if fs::read(&closed).is_err() {
            assert!(adopt(&from, &to).is_err());
            assert!(!to.exists());
            assert_eq!(fs::read_dir(to.parent().unwrap()).unwrap().count(), 0);
        }
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(adopt(&from, &to).unwrap());
        fs::remove_dir_all(dir).unwrap();
    }
}
