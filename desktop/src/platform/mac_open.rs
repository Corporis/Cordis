//! Choosing a file, as `fileImporter` does on a Mac: an `NSOpenPanel`,
//! one file, starting where it is told to.

use std::path::{Path, PathBuf};

use objc2::MainThreadMarker;
use objc2::rc::Retained;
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
    run_directory_panel(&directory_panel(marker, start))
}

/// The panel that lets the sandbox into `start`: its button says Allow,
/// and `message` says what to do (`home_access.rs`).
pub fn allow_directory(start: &Path, message: &str) -> Option<PathBuf> {
    let marker = MainThreadMarker::new()?;
    let panel = directory_panel(marker, start);
    panel.setPrompt(Some(&NSString::from_str("Allow")));
    panel.setMessage(Some(&NSString::from_str(message)));
    panel.setCanCreateDirectories(false);
    run_directory_panel(&panel)
}

fn directory_panel(marker: MainThreadMarker, start: &Path) -> Retained<NSOpenPanel> {
    let panel = NSOpenPanel::openPanel(marker);
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setAllowsMultipleSelection(false);
    panel.setShowsHiddenFiles(true);
    let directory =
        NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&start.to_string_lossy()), true);
    panel.setDirectoryURL(Some(&directory));
    panel
}

fn run_directory_panel(panel: &NSOpenPanel) -> Option<PathBuf> {
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    let url = panel.URLs().firstObject()?;
    url.path().map(|path| PathBuf::from(path.to_string()))
}
