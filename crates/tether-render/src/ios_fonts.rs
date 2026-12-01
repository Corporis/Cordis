//! The fonts an iPhone has, found the way the system finds them.
//!
//! On a Mac fontdb reads the system's font folders itself. On an iPhone it
//! would look in Linux's, so CoreText is asked instead: every font this app
//! may use, by the file it lives in. A font with no file — a system face
//! CoreText composes on the fly — is skipped; Menlo, which the terminal
//! draws in, is a file.

use std::collections::BTreeSet;

use glyphon::fontdb;
use objc2_core_foundation::{CFArray, CFURL};
use objc2_core_text::{CTFontCollection, CTFontDescriptor, kCTFontURLAttribute};

/// The monospace family a terminal is drawn in when none was chosen.
pub(crate) const MONOSPACE: &str = "Menlo";

/// Adds every font file CoreText lists to `db`.
pub(crate) fn load(db: &mut fontdb::Database) {
    for path in font_files() {
        // A file that will not parse is one font fewer, not a failure.
        let _ = db.load_font_file(&path);
    }
}

fn font_files() -> BTreeSet<std::path::PathBuf> {
    // SAFETY: no options: every font available to this process.
    let collection = unsafe { CTFontCollection::from_available_fonts(None) };
    // SAFETY: the collection was just made and is not shared.
    let Some(descriptors) = (unsafe { collection.matching_font_descriptors() }) else {
        return BTreeSet::new();
    };
    // SAFETY: CoreText documents the array as holding font descriptors.
    let descriptors: &CFArray<CTFontDescriptor> = unsafe { descriptors.cast_unchecked() };
    descriptors
        .iter()
        .filter_map(|descriptor| {
            // SAFETY: the key is CoreText's own immutable constant.
            let url = unsafe { descriptor.attribute(kCTFontURLAttribute) }?;
            url.downcast::<CFURL>().ok()?.to_file_path()
        })
        .collect()
}
