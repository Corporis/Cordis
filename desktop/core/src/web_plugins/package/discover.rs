//! Finding what is installed: the directory, the ids on disk, and the
//! packages that validate.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::web_plugins::Package;

use super::BACKUP;
use super::lifecycle::{lock_packages, recover_updates};
use super::validate::validate;
use crate::web_plugins::manifest::{self, Manifest};
use crate::web_plugins::plugin::WebPlugin;

/// `Cordis/Plugins` under this account's application support.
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
    validate(&dest).is_ok_and(|manifest| manifest.id == id).then_some(dest)
}

/// Packages under `dir`, sorted by id. One that does not validate is skipped.
pub fn load(dir: &Path) -> Vec<Arc<dyn Package>> {
    if !dir.is_dir() {
        return Vec::new();
    }
    let _lock = match lock_packages(dir).and_then(|lock| recover_updates(dir).map(|_| lock)) {
        Ok(lock) => lock,
        Err(error) => {
            eprintln!("cordis-desktop: plugins: {error}");
            return Vec::new();
        }
    };
    packages(dir)
        .into_iter()
        .map(|(manifest, path)| Arc::new(WebPlugin::open(manifest, path)) as Arc<dyn Package>)
        .collect()
}

/// One published copy of a package's directory. An install or update
/// publishes a whole new directory under the package's name, so a copy
/// another process published differs from the one read before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InstalledCopy {
    made: Option<std::time::SystemTime>,
    #[cfg(unix)]
    inode: (u64, u64),
}

pub(crate) fn installed_copy(path: &Path) -> Option<InstalledCopy> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    Some(InstalledCopy {
        made: metadata.created().ok(),
        #[cfg(unix)]
        inode: {
            use std::os::unix::fs::MetadataExt;
            (metadata.dev(), metadata.ino())
        },
    })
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
            eprintln!("cordis-desktop: plugins: {error}");
            return Vec::new();
        }
    };
    let mut plugins = BTreeMap::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            eprintln!("cordis-desktop: plugins: skipped");
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if !manifest::valid_id(name) {
            eprintln!("cordis-desktop: plugins: skipped");
            continue;
        }
        match validate(&entry.path()) {
            Ok(manifest) if manifest.id == name => {
                plugins.insert(manifest.id.clone(), (manifest, entry.path()));
            }
            Ok(_) => eprintln!("cordis-desktop: plugins: {name}: malformed"),
            Err(error) => eprintln!("cordis-desktop: plugins: {name}: {error}"),
        }
    }
    plugins.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_plugins::fixtures::{sample_manifest, scratch, write_package};
    use crate::web_plugins::package::install;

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
        // What was read before the files changed knows it was replaced, as
        // an update another process publishes replaces it.
        let read = reopen(&plugins, &id).unwrap();
        assert!(!read.replaced_on_disk());
        super::super::update(&id, &source, &plugins).unwrap();
        assert!(read.replaced_on_disk());
        assert!(!reopen(&plugins, &id).unwrap().replaced_on_disk());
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
        std::fs::create_dir(root.join(".install-leftover")).unwrap();
        let ids = ids_on_disk(&root).unwrap();
        assert_eq!(
            ids.iter().map(String::as_str).collect::<Vec<_>>(),
            ["dev.example.broken", "dev.example.jobs"]
        );
        std::fs::create_dir(root.join(format!("{BACKUP}dev.example.jobs--x"))).unwrap();
        assert_eq!(ids_on_disk(&root), None);
        std::fs::remove_dir_all(root).unwrap();
    }
}
