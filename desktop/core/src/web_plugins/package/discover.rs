//! Finding what is installed: the directory, the ids on disk, and the
//! packages that validate.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::web_plugins::Package;

use super::BACKUP;
use super::lifecycle::{lock_packages, recover_updates};
use super::validate::validate;
use crate::web_plugins::manifest::{self, Manifest};
use crate::web_plugins::plugin::WebPlugin;

/// `Tether/Plugins` under this account's application support.
pub fn directory() -> Option<PathBuf> {
    crate::storage::support_dir().map(|dir| dir.join("Plugins"))
}

/// The ids that have something under `dir`, without validating any of it.
/// `None` when that cannot be told: the caller then assumes nothing is gone.
pub fn ids_on_disk(dir: &Path) -> Option<BTreeSet<String>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Some(Default::default());
        }
        Err(_) => return None,
    };
    let mut ids = BTreeSet::new();
    for entry in entries {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_str()?;
        if name.starts_with(BACKUP) {
            // An update was interrupted, and its package has not been put back.
            return None;
        }
        if name.starts_with('.') {
            continue;
        }
        if manifest::valid_id(name) {
            ids.insert(name.to_owned());
        } else if uuid::Uuid::parse_str(name).is_ok() {
            // A SwiftUI installation is named at random; its manifest has the id.
            let text = std::fs::read_to_string(entry.path().join("manifest.json")).ok()?;
            ids.insert(manifest::parse(&text).ok()?.id);
        }
    }
    Some(ids)
}

pub(super) fn installed_dir(root: &Path, id: &str) -> bool {
    installation(root, id).is_some()
}

pub(super) fn installation(root: &Path, id: &str) -> Option<PathBuf> {
    if !manifest::valid_id(id) {
        return None;
    }
    let dest = root.join(id);
    if validate(&dest).is_ok_and(|manifest| manifest.id == id) {
        return Some(dest);
    }
    // The SwiftUI host stored installed packages in randomly named directories.
    packages(root).into_iter().find_map(|(manifest, path)| (manifest.id == id).then_some(path))
}

/// Packages under `dir`, sorted by id. One that does not validate is skipped.
pub fn load(dir: &Path) -> Vec<Arc<dyn Package>> {
    if !dir.is_dir() {
        return Vec::new();
    }
    let _lock = match lock_packages(dir).and_then(|lock| recover_updates(dir).map(|_| lock)) {
        Ok(lock) => lock,
        Err(error) => {
            eprintln!("tether-desktop: plugins: {error}");
            return Vec::new();
        }
    };
    packages(dir)
        .into_iter()
        .map(|(manifest, path)| Arc::new(WebPlugin::open(manifest, path)) as Arc<dyn Package>)
        .collect()
}

/// The installed copy of `id`, read from disk again: what Reload binds after
/// the package's files were replaced outside the app (`--update-plugin`).
pub fn reopen(dir: &Path, id: &str) -> Result<Arc<dyn Package>, &'static str> {
    let _lock = lock_packages(dir)?;
    if !recover_updates(dir)? {
        return Err("update cleanup required");
    }
    let path = installation(dir, id).ok_or("not installed")?;
    let manifest = validate(&path)?;
    Ok(Arc::new(WebPlugin::open(manifest, path)))
}

fn packages(dir: &Path) -> Vec<(Manifest, PathBuf)> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            eprintln!("tether-desktop: plugins: {error}");
            return Vec::new();
        }
    };
    let mut plugins = BTreeMap::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            eprintln!("tether-desktop: plugins: skipped");
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let legacy = uuid::Uuid::parse_str(name).is_ok();
        if !legacy && !manifest::valid_id(name) {
            eprintln!("tether-desktop: plugins: skipped");
            continue;
        }
        match validate(&entry.path()) {
            Ok(manifest) if manifest.id == name || legacy => {
                prefer(&mut plugins, manifest, entry.path(), name);
            }
            Ok(_) => eprintln!("tether-desktop: plugins: {name}: malformed"),
            Err(error) => eprintln!("tether-desktop: plugins: {name}: {error}"),
        }
    }
    plugins.into_values().collect()
}

/// Keeps one package for each id: the one in a directory named for it, or
/// else the SwiftUI host's randomly named one that sorts first.
fn prefer(
    plugins: &mut BTreeMap<String, (Manifest, PathBuf)>,
    manifest: Manifest,
    path: PathBuf,
    name: &str,
) {
    match plugins.entry(manifest.id.clone()) {
        Entry::Vacant(entry) => {
            entry.insert((manifest, path));
        }
        Entry::Occupied(mut entry) => {
            if manifest.id == name
                || (entry.get().1.file_name().is_none_or(|old| old != manifest.id.as_str())
                    && path < entry.get().1)
            {
                entry.insert((manifest, path));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_plugins::fixtures::{sample_manifest, scratch, write_package};
    use crate::web_plugins::package::{install, uninstall};

    #[test]
    fn swiftui_installations_keep_their_manifest_identity() {
        let root = scratch();
        let legacy = root.join("EC03423C-D8FD-44BB-A27C-88FF2860AC32");
        write_package(&legacy, &sample_manifest(""), "<p>Installed with SwiftUI</p>");
        let id = "dev.example.jobs";
        assert_eq!(load(&root)[0].metadata().id, id);
        assert!(installed_dir(&root, id));
        assert_eq!(install(&legacy, &root).err(), Some("already installed"));
        uninstall(id, &root).unwrap();
        assert!(!legacy.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reopen_reads_the_installed_files_again() {
        let root = scratch();
        let source = root.join("source");
        write_package(&source, &sample_manifest(""), "<p>first</p>");
        let installed = install(&source, &root.join("plugins")).unwrap();
        let id = installed.metadata().id;
        let plugins = root.join("plugins");
        // Replaced outside the app, as `--update-plugin` does.
        let renamed = sample_manifest("").replace("\"Jobs\"", "\"Jobs Again\"");
        write_package(&plugins.join(&id), &renamed, "<p>second</p>");
        assert_eq!(reopen(&plugins, &id).unwrap().metadata().name, "Jobs Again");
        assert_eq!(reopen(&plugins, "dev.example.missing").err(), Some("not installed"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn what_is_on_disk_is_named_without_validating_it() {
        let root = scratch();
        assert_eq!(ids_on_disk(&root.join("missing")), Some(Default::default()));
        write_package(&root.join("dev.example.jobs"), &sample_manifest(""), "<p></p>");
        // A package that no longer validates is still there, and keeps what is its.
        std::fs::create_dir(root.join("dev.example.broken")).unwrap();
        let legacy = root.join("EC03423C-D8FD-44BB-A27C-88FF2860AC32");
        let other = sample_manifest("").replace("dev.example.jobs", "dev.example.legacy");
        write_package(&legacy, &other, "<p></p>");
        std::fs::create_dir(root.join(".install-leftover")).unwrap();
        let ids = ids_on_disk(&root).unwrap();
        assert_eq!(
            ids.iter().map(String::as_str).collect::<Vec<_>>(),
            ["dev.example.broken", "dev.example.jobs", "dev.example.legacy"]
        );
        std::fs::remove_file(legacy.join("manifest.json")).unwrap();
        assert_eq!(ids_on_disk(&root), None);
        std::fs::remove_dir_all(&legacy).unwrap();
        std::fs::create_dir(root.join(format!("{BACKUP}dev.example.jobs--x"))).unwrap();
        assert_eq!(ids_on_disk(&root), None);
        std::fs::remove_dir_all(root).unwrap();
    }
}
