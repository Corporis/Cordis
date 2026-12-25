//! Folders the person chose, reached again at every launch (App Sandbox).
//!
//! An open panel lets the app into what the person chose for this run. To
//! keep it, the folder becomes a security-scoped bookmark while that grant
//! stands, and each launch resolves the bookmark and starts access before
//! anything reads. What is kept, and where, is
//! `cordis_desktop_core::folder_grants`. Outside the sandbox every folder
//! is simply there: nothing is kept, and nothing reached again.

use std::path::{Path, PathBuf};

use cordis_desktop_core::folder_grants::Grants;
use cordis_desktop_core::{home, sandbox};
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2_foundation::{
    NSData, NSError, NSString, NSURL, NSURLBookmarkCreationOptions, NSURLBookmarkResolutionOptions,
};

/// Every kept folder, resolved and opened for this run; then the home
/// folder is reachable when one of them holds it. A stale bookmark is made
/// again. One that does not resolve — a volume not mounted — stays kept
/// for a later launch.
pub fn reach_kept_folders() {
    if !sandbox::active() {
        return;
    }
    let kept = Grants::load();
    let mut grants = Grants { bookmarks: Default::default(), ..kept.clone() };
    for (path, data) in &kept.bookmarks {
        match open(data) {
            Ok((folder, fresh)) => {
                grants.bookmarks.insert(folder, fresh.unwrap_or_else(|| data.clone()));
            }
            Err(error) => {
                eprintln!("cordis-desktop: {}: {error}", path.display());
                grants.bookmarks.insert(path.clone(), data.clone());
            }
        }
    }
    if grants != kept
        && let Err(error) = grants.save()
    {
        eprintln!("cordis-desktop: kept folders: {error}");
    }
    if home::folder().is_some_and(|folder| grants.covers(&folder)) {
        home::reached();
    }
}

/// Keeps `folder`, just chosen in an open panel, for later launches. The
/// home folder, or one that holds it, is reachable from now on.
pub fn keep_folder(folder: &Path) -> Result<(), String> {
    if !sandbox::active() {
        return Ok(());
    }
    let url =
        NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&folder.to_string_lossy()), true);
    let data = bookmark(&url)?;
    let mut grants = Grants::load();
    grants.bookmarks.insert(folder.to_path_buf(), data);
    let home = home::folder().is_some_and(|home| home.starts_with(folder));
    if home {
        grants.home_declined = false;
    }
    grants.save()?;
    if home {
        home::reached();
    }
    Ok(())
}

/// The person turned the home folder down: not asked again at launch.
pub fn decline_home() -> Result<(), String> {
    Grants { home_declined: true, ..Grants::load() }.save()
}

/// The folder `data` names, with access started for this run, and a new
/// bookmark when that one went stale.
fn open(data: &[u8]) -> Result<(PathBuf, Option<Vec<u8>>), String> {
    let mut stale = Bool::NO;
    // SAFETY: `stale` is a live `BOOL` the call writes once.
    let url = unsafe {
        NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
            &NSData::with_bytes(data),
            NSURLBookmarkResolutionOptions::WithSecurityScope
                | NSURLBookmarkResolutionOptions::WithoutUI,
            None,
            &mut stale,
        )
    }
    .map_err(|error| describe(&error))?;
    // Held for the life of the process: nothing stops it.
    // SAFETY: `url` is a resolved security-scoped bookmark.
    if !unsafe { url.startAccessingSecurityScopedResource() } {
        return Err("access was not granted".into());
    }
    let path = url.path().ok_or("the bookmark names no path")?;
    let fresh = if stale.as_bool() { Some(bookmark(&url)?) } else { None };
    Ok((PathBuf::from(path.to_string()), fresh))
}

fn bookmark(url: &NSURL) -> Result<Vec<u8>, String> {
    url.bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
        NSURLBookmarkCreationOptions::WithSecurityScope,
        None,
        None,
    )
    .map(|data| data.to_vec())
    .map_err(|error| describe(&error))
}

fn describe(error: &Retained<NSError>) -> String {
    error.localizedDescription().to_string()
}
