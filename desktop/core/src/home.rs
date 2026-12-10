//! The person's own home folder, and whether this app may read it.
//!
//! Not `$HOME`: a sandboxed Mac app's is its container
//! (`~/Library/Containers/<id>/Data`), which holds no `~/.ssh`. The
//! account's home comes from the password database. The sandbox lets the
//! app into it only once the person has chosen it in an open panel
//! (`folder_grants`, kept for later launches); until the platform says so
//! with [`reached`], [`reachable`] is `None` and everything that reads
//! `~/.ssh` — the configuration, `known_hosts`, key files, OpenSSH — reads
//! nothing, quietly. Elsewhere the home folder is simply there.
//!
//! What the app keeps for itself — application support, `~/.cache/cordis`
//! — stays where the platform puts it, in the container on a Mac.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static REACHED: AtomicBool = AtomicBool::new(!cfg!(target_os = "macos"));

/// The person's home folder, whether or not it may be read: where a panel
/// opens, and what `~` abbreviates.
pub fn folder() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        static FOLDER: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        FOLDER.get_or_init(account_home).clone()
    }
    #[cfg(not(target_os = "macos"))]
    {
        dirs::home_dir()
    }
}

/// The home folder, while this app may read it.
pub fn reachable() -> Option<PathBuf> {
    folder().filter(|_| REACHED.load(Ordering::SeqCst))
}

/// The platform has started access to the home folder.
pub fn reached() {
    REACHED.store(true, Ordering::SeqCst);
}

/// `pw_dir` for this process's user.
#[cfg(target_os = "macos")]
fn account_home() -> Option<PathBuf> {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    let mut buffer = vec![0 as libc::c_char; 16 * 1024];
    // SAFETY: a zeroed `passwd` is a valid out-parameter; its pointers are
    // only read after `getpwuid_r` filled them from `buffer`.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is to live storage of the stated length.
    let status = unsafe {
        libc::getpwuid_r(libc::getuid(), &mut entry, buffer.as_mut_ptr(), buffer.len(), &mut found)
    };
    if status != 0 || found.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    // SAFETY: `pw_dir` points into `buffer`, NUL-terminated, while it lives.
    let dir = unsafe { CStr::from_ptr(entry.pw_dir) };
    Some(PathBuf::from(OsStr::from_bytes(dir.to_bytes()))).filter(|path| path.is_absolute())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_home_folder_is_the_accounts_and_absolute() {
        let folder = super::folder().expect("this account has a home");
        assert!(folder.is_absolute());
        assert!(!folder.to_string_lossy().contains("/Library/Containers/"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_mac_reads_the_home_folder_only_once_it_is_reached() {
        // Tests share the process: this is the one that reaches it.
        assert_eq!(super::reachable(), None);
        super::reached();
        assert_eq!(super::reachable(), super::folder());
    }
}
