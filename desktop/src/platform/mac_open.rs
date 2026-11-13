//! Choosing a file, as `fileImporter` does on a Mac: an `NSOpenPanel`,
//! one file, starting where it is told to.

use std::path::{Path, PathBuf};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
use objc2_foundation::{NSString, NSURL};

/// The file a person chose, or `None`. Blocks while the panel is open; call
/// it outside any GPUI update.
pub fn choose_file(start: &Path) -> Option<PathBuf> {
    let marker = MainThreadMarker::new()?;
    let panel = NSOpenPanel::openPanel(marker);
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(false);
    // Dot files are what a key directory holds.
    panel.setShowsHiddenFiles(true);
    let directory =
        NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&start.to_string_lossy()), true);
    panel.setDirectoryURL(Some(&directory));
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    let url = panel.URLs().firstObject()?;
    url.path().map(|path| PathBuf::from(path.to_string()))
}

/// A directory, the way Install picks a plugin package. Blocks while the
/// panel is open; call it outside any GPUI update.
pub fn choose_directory(start: &Path) -> Option<PathBuf> {
    let marker = MainThreadMarker::new()?;
    let panel = NSOpenPanel::openPanel(marker);
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setAllowsMultipleSelection(false);
    panel.setShowsHiddenFiles(true);
    let directory =
        NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&start.to_string_lossy()), true);
    panel.setDirectoryURL(Some(&directory));
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    let url = panel.URLs().firstObject()?;
    url.path().map(|path| PathBuf::from(path.to_string()))
}
