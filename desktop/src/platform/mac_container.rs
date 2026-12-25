//! What a sandboxed Cordis kept, taken over by one that is not
//! (`cordis_desktop_core::sandbox`, Decisions/0041).
//!
//! The system does this the other way round by itself
//! (`container-migration.plist`). Out of the sandbox nobody does, and the
//! host library, plugins and history would seem to be gone.

use std::path::Path;

use cordis_desktop_core::{home, sandbox, storage};
use objc2_foundation::{NSBundle, NSDictionary, NSString, NSURL, NSUserDefaults};

/// Preferences the system writes for every app, the container's own paths
/// among them: not Cordis's to carry over.
const SYSTEMS: [&str; 2] = ["NS", "com.apple."];

/// At launch, before anything reads the support folder: the container's
/// copied in when this account has none yet, and its preferences with it.
/// A program run outside a bundle has no container to look in.
pub fn adopt_container() {
    if sandbox::active() {
        return;
    }
    let Some(bundle) = NSBundle::mainBundle().bundleIdentifier() else { return };
    let (Some(home), Some(support)) = (home::folder(), storage::support_dir()) else { return };
    let library = sandbox::container(&home, &bundle.to_string()).join("Library");
    let Some(name) = support.file_name() else { return };
    match sandbox::adopt(&library.join("Application Support").join(name), &support) {
        Ok(true) => adopt_preferences(&library.join(format!("Preferences/{bundle}.plist"))),
        Ok(false) => {}
        Err(error) => eprintln!("cordis-desktop: {}: {error}", library.display()),
    }
}

/// Cordis's own preferences in `file` that are not set here: the columns'
/// widths and the key bindings.
fn adopt_preferences(file: &Path) {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()));
    // SAFETY: a property list's dictionary has string keys and plist values.
    let kept = unsafe { NSDictionary::<NSString>::dictionaryWithContentsOfURL_error(&url) };
    let kept = match kept {
        Ok(kept) => kept,
        Err(error) => {
            eprintln!("cordis-desktop: {}: {}", file.display(), error.localizedDescription());
            return;
        }
    };
    let defaults = NSUserDefaults::standardUserDefaults();
    for key in kept.allKeys() {
        if !is_ours(&key.to_string()) || defaults.objectForKey(&key).is_some() {
            continue;
        }
        if let Some(value) = kept.objectForKey(&key) {
            // SAFETY: the value came from a property list, which is what
            // user defaults take.
            unsafe { defaults.setObject_forKey(Some(&value), &key) };
        }
    }
}

fn is_ours(key: &str) -> bool {
    !SYSTEMS.iter().any(|prefix| key.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_cordis_s_own_preferences_are_carried_over() {
        assert!(is_ours("workspace.inspectorWidth"));
        assert!(is_ours("keyBindings.sync.v1"));
        assert!(!is_ours("NSOSPLastRootDirectory"));
        assert!(!is_ours("com.apple.WebPrivacy.DefaultContentRuleListVersion"));
    }
}
