//! The person's own home folder, and whether this app may read it.
//!
//! Not `$HOME`: a sandboxed Mac app's is its container
//! (`~/Library/Containers/<id>/Data`), which holds no `~/.ssh`. The
//! account's home comes from the password database. The sandbox lets the
//! app into it only once the person has chosen it in an open panel
//! (`folder_grants`, kept for later launches); until the platform says so
//! with [`reached`], [`reachable`] is `None` and everything that reads
//! `~/.ssh` — the configuration, `known_hosts`, key files, OpenSSH — reads
//! nothing, quietly. Elsewhere, and in a Mac app outside the sandbox
//! (`sandbox`), the home folder is simply there.
//!
//! What the app keeps for itself — application support, `~/.cache/cordis`
//! — stays where the platform puts it, in the container when sandboxed.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether the sandbox was let into the home folder.
static REACHED: AtomicBool = AtomicBool::new(false);

/// The person's home folder, whether or not it may be read: where a panel
/// opens, and what `~` abbreviates.
pub fn folder() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        account().map(|(_, home)| home)
    }
    #[cfg(not(target_os = "macos"))]
    {
        dirs::home_dir()
    }
}

/// This account's login name: whom `ssh` logs in as on this machine.
pub fn account_name() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        account().map(|(name, _)| name)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::env::var("USER").or_else(|_| std::env::var("USERNAME")).ok()
    }
}

/// The home folder, while this app may read it.
pub fn reachable() -> Option<PathBuf> {
    folder().filter(|_| readable(crate::sandbox::active(), REACHED.load(Ordering::SeqCst)))
}

/// Only the sandbox keeps the app out, until the person lets it in.
fn readable(sandboxed: bool, reached: bool) -> bool {
    !sandboxed || reached
}

/// The platform has started access to the home folder.
pub fn reached() {
    REACHED.store(true, Ordering::SeqCst);
}

/// `pw_name` and `pw_dir` for this process's user, read once.
#[cfg(target_os = "macos")]
fn account() -> Option<(String, PathBuf)> {
    static ACCOUNT: std::sync::OnceLock<Option<(String, PathBuf)>> = std::sync::OnceLock::new();
    ACCOUNT.get_or_init(read_account).clone()
}

#[cfg(target_os = "macos")]
fn read_account() -> Option<(String, PathBuf)> {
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
    if status != 0 || found.is_null() || entry.pw_dir.is_null() || entry.pw_name.is_null() {
        return None;
    }
    // SAFETY: both point into `buffer`, NUL-terminated, while it lives.
    let (name, dir) = unsafe { (CStr::from_ptr(entry.pw_name), CStr::from_ptr(entry.pw_dir)) };
    let home = PathBuf::from(OsStr::from_bytes(dir.to_bytes()));
    let name = name.to_str().ok().filter(|name| !name.is_empty())?.to_owned();
    home.is_absolute().then_some((name, home))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_home_folder_is_the_accounts_and_absolute() {
        assert!(super::account_name().is_some_and(|name| !name.is_empty()));
        let folder = super::folder().expect("this account has a home");
        assert!(folder.is_absolute());
        assert!(!folder.to_string_lossy().contains("/Library/Containers/"));
    }

    #[test]
    fn only_a_sandboxed_app_waits_to_be_let_into_the_home_folder() {
        assert!(!super::readable(true, false));
        assert!(super::readable(true, true));
        assert!(super::readable(false, false));
    }
}
