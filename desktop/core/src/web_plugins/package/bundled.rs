//! Packages that ship inside the app, as the built-in plugins do: the app
//! bundle carries each one's folder (`Contents/Resources/Plugins`, put
//! there by `scripts/build-app.sh` from `desktop/bundled-plugins`).
//!
//! Each launch installs one that is missing, and updates the installed
//! copy when this app carries a different one than the copy it last put
//! there — so installing an app brings its plugins with it. An update made
//! since, from the command line or Update…, stays until an app carrying
//! another copy is installed. A bundled package is turned off, not
//! uninstalled.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

use super::cli::allow_declared;
use super::discover::installation;
use super::validate::validate;
use super::{install, update};

/// What each bundled package was when the app last put it in place, by id.
const ALIGNED: &str = ".bundled.json";

static BUNDLED: OnceLock<BTreeSet<String>> = OnceLock::new();

/// Whether `id` ships inside this app: it has no Uninstall.
pub fn is_bundled(id: &str) -> bool {
    BUNDLED.get().is_some_and(|ids| ids.contains(id))
}

/// Puts every package under `bundled` in place under `plugins_root`, as
/// the module says, and allows what each declares, as installing does.
/// Called once, at launch; what fails is logged and the rest goes on.
pub fn align_bundled(bundled: &Path, plugins_root: &Path, store: Option<&Path>) {
    let ids = align(bundled, plugins_root, store);
    let _ = BUNDLED.set(ids);
}

fn align(bundled: &Path, plugins_root: &Path, store: Option<&Path>) -> BTreeSet<String> {
    let Ok(entries) = std::fs::read_dir(bundled) else { return BTreeSet::new() };
    let record = plugins_root.join(ALIGNED);
    let mut aligned: BTreeMap<String, String> = std::fs::read_to_string(&record)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let before = aligned.clone();
    let mut ids = BTreeSet::new();
    for entry in entries.flatten() {
        let source = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let (Ok(manifest), Some(digest)) = (validate(&source), digest(&source)) else {
            eprintln!("cordis-desktop: bundled plugins: {}: malformed", source.display());
            continue;
        };
        let id = manifest.id;
        ids.insert(id.clone());
        let installed = installation(plugins_root, &id).is_some();
        if installed && aligned.get(&id) == Some(&digest) {
            continue;
        }
        let placed = if installed {
            update(&id, &source, plugins_root)
        } else {
            std::fs::create_dir_all(plugins_root)
                .map_err(|_| "unreadable")
                .and_then(|()| install(&source, plugins_root))
        };
        match placed.and_then(|package| allow_declared(&*package, store)) {
            Ok(()) => {
                aligned.insert(id, digest);
            }
            Err(error) => eprintln!("cordis-desktop: bundled plugins: {id}: {error}"),
        }
    }
    if aligned != before
        && let Err(error) = crate::storage::write_atomically(
            &record,
            serde_json::to_string(&aligned).unwrap_or_default().as_bytes(),
        )
    {
        eprintln!("cordis-desktop: bundled plugins: {error}");
    }
    ids
}

/// The package's files, names and bytes, as one hash; hidden files left
/// out, as the package listing leaves them out.
fn digest(root: &Path) -> Option<String> {
    let mut files = Vec::new();
    collect(root, root, &mut files)?;
    files.sort();
    let mut hash = Sha256::new();
    for (name, path) in files {
        let bytes = std::fs::read(path).ok()?;
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    Some(hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) -> Option<()> {
    for entry in std::fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let kind = entry.file_type().ok()?;
        if kind.is_dir() {
            collect(root, &path, files)?;
        } else if kind.is_file() {
            let name = path.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/");
            files.push((name, path));
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_plugins::fixtures::{sample_manifest, scratch, write_package};
    use crate::web_plugins::package::reopen;

    fn page(plugins: &Path) -> String {
        std::fs::read_to_string(plugins.join("dev.example.jobs/web/index.html")).unwrap()
    }

    #[test]
    fn the_app_s_copy_is_installed_and_follows_the_app_not_a_later_update() {
        let root = scratch();
        let (bundled, plugins) = (root.join("bundled"), root.join("plugins"));
        write_package(&bundled.join("jobs"), &sample_manifest(""), "<p>first</p>");

        assert_eq!(
            align(&bundled, &plugins, None).into_iter().collect::<Vec<_>>(),
            ["dev.example.jobs"]
        );
        assert_eq!(page(&plugins), "<p>first</p>", "missing: installed");

        // A developer's update since stays while the app carries the same copy.
        let newer = root.join("newer");
        write_package(&newer, &sample_manifest(""), "<p>mine</p>");
        update("dev.example.jobs", &newer, &plugins).unwrap();
        align(&bundled, &plugins, None);
        assert_eq!(page(&plugins), "<p>mine</p>");

        // An app carrying another copy puts it in place.
        write_package(&bundled.join("jobs"), &sample_manifest(""), "<p>second</p>");
        align(&bundled, &plugins, None);
        assert_eq!(page(&plugins), "<p>second</p>");
        assert!(reopen(&plugins, "dev.example.jobs").is_ok());

        // Removed by hand, it comes back.
        std::fs::remove_dir_all(plugins.join("dev.example.jobs")).unwrap();
        align(&bundled, &plugins, None);
        assert_eq!(page(&plugins), "<p>second</p>");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_bundle_is_no_bundled_plugin() {
        let root = scratch();
        assert!(align(&root.join("missing"), &root.join("plugins"), None).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
