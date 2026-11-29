//! Publishing a package: the lock, install, update, uninstall, and recovery
//! from an update that was interrupted.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::web_plugins::Package;

use super::BACKUP;
use super::discover::{installation, installed_dir};
use super::validate::{copy_into, validate};
use crate::web_plugins::manifest::{self, Manifest};
use crate::web_plugins::plugin::WebPlugin;

const STAGING: &str = ".install-";
/// A staging directory this old belongs to a process that died. A copy is
/// bounded by `MAX_TOTAL`, and an update stages before it takes the lock.
const STALE_STAGING: std::time::Duration = std::time::Duration::from_secs(60 * 60);

// The lock file stays in place: removing it would let another process lock a
// different inode. The OS releases its lock even when a publisher crashes.
pub(super) fn lock_packages(root: &Path) -> Result<File, &'static str> {
    std::fs::create_dir_all(root).map_err(|_| "unreadable")?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".packages.lock"))
        .map_err(|_| "unreadable")?;
    file.lock().map_err(|_| "unreadable")?;
    Ok(file)
}

// An interruption between the two publication renames leaves the complete old
// package here. Official readers and writers recover it while holding the lock.
pub(super) fn recover_updates(root: &Path) -> Result<bool, &'static str> {
    let mut cleaned = true;
    for entry in std::fs::read_dir(root).map_err(|_| "unreadable")? {
        let entry = entry.map_err(|_| "unreadable")?;
        let name = entry.file_name();
        if stale_staging(&entry) {
            if let Err(error) = std::fs::remove_dir_all(entry.path()) {
                eprintln!("tether-desktop: plugin staging cleanup: {error}");
            }
            continue;
        }
        let Some((destination, token)) = name
            .to_str()
            .and_then(|name| name.strip_prefix(BACKUP))
            .and_then(|name| name.rsplit_once("--"))
        else {
            continue;
        };
        if uuid::Uuid::parse_str(token).is_err()
            || !(manifest::valid_id(destination) || uuid::Uuid::parse_str(destination).is_ok())
        {
            continue;
        }
        let backup = entry.path();
        let dest = root.join(destination);
        if let Ok(active) = validate(&dest) {
            if validate(&backup).is_ok_and(|old| old.id != active.id) {
                return Err("update recovery required");
            }
            if let Err(error) = std::fs::remove_dir_all(&backup) {
                cleaned = false;
                eprintln!("tether-desktop: plugin backup cleanup: {error}");
            }
        } else {
            if std::fs::symlink_metadata(&dest).is_ok() {
                return Err("update recovery required");
            }
            let old = validate(&backup).map_err(|_| "update recovery required")?;
            if manifest::valid_id(destination) && old.id != destination {
                return Err("update recovery required");
            }
            std::fs::rename(&backup, dest).map_err(|_| "update recovery required")?;
        }
    }
    Ok(cleaned)
}

/// A staging directory whose installer crashed before `Staged` could drop.
fn stale_staging(entry: &std::fs::DirEntry) -> bool {
    let name = entry.file_name();
    name.to_str()
        .and_then(|name| name.strip_prefix(STAGING))
        .is_some_and(|token| uuid::Uuid::parse_str(token).is_ok())
        && entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > STALE_STAGING)
}

/// Copies `source` into `plugins_root/<id>`. Refuses when that id is already there.
pub fn install(source: &Path, plugins_root: &Path) -> Result<Arc<dyn Package>, &'static str> {
    let manifest = validate(source)?;
    let _lock = lock_packages(plugins_root)?;
    if !recover_updates(plugins_root)? {
        return Err("update cleanup required");
    }
    let dest = plugins_root.join(&manifest.id);
    if dest.parent() != Some(plugins_root) {
        return Err("malformed");
    }
    if std::fs::symlink_metadata(&dest).is_ok() || installed_dir(plugins_root, &manifest.id) {
        return Err("already installed");
    }
    let staged = Staged::copy(source, plugins_root, &manifest)?;
    std::fs::rename(&staged.path, &dest).map_err(|_| {
        if std::fs::symlink_metadata(&dest).is_ok() { "already installed" } else { "unreadable" }
    })?;
    Ok(Arc::new(WebPlugin::open(staged.manifest.clone(), dest)))
}

/// Replaces only an existing installation of `id`. Preferences and grants live
/// outside the package and are not changed. Legacy UUID directory names work too.
pub fn update(
    id: &str,
    source: &Path,
    plugins_root: &Path,
) -> Result<Arc<dyn Package>, &'static str> {
    if !manifest::valid_id(id) {
        return Err("malformed");
    }
    let manifest = validate(source)?;
    if manifest.id != id {
        return Err("different plugin");
    }
    std::fs::create_dir_all(plugins_root).map_err(|_| "unreadable")?;
    let staged = Staged::copy(source, plugins_root, &manifest)?;
    let _lock = lock_packages(plugins_root)?;
    if !recover_updates(plugins_root)? {
        return Err("update cleanup required");
    }
    let dest = installation(plugins_root, id).ok_or("not installed")?;
    replace_package(&staged.path, &dest)?;
    Ok(Arc::new(WebPlugin::open(staged.manifest.clone(), dest)))
}

// Caller holds the package lock and has completely validated `staged`.
fn replace_package(staged: &Path, dest: &Path) -> Result<(), &'static str> {
    let root = dest.parent().ok_or("malformed")?;
    let destination = dest.file_name().and_then(|name| name.to_str()).ok_or("malformed")?;
    let backup = root.join(format!("{BACKUP}{destination}--{}", uuid::Uuid::new_v4()));
    std::fs::rename(dest, &backup).map_err(|_| "unreadable")?;
    if std::fs::rename(staged, dest).is_err() {
        return match std::fs::rename(&backup, dest) {
            Ok(()) => Err("unreadable"),
            Err(_) => Err("update recovery required"),
        };
    }
    if let Err(error) = std::fs::remove_dir_all(&backup) {
        eprintln!("tether-desktop: plugin backup cleanup: {error}");
    }
    Ok(())
}

struct Staged {
    path: PathBuf,
    manifest: Manifest,
}

impl Staged {
    fn copy(source: &Path, root: &Path, expected: &Manifest) -> Result<Self, &'static str> {
        let path = root.join(format!("{STAGING}{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).map_err(|_| "unreadable")?;
        let staged = Self { path, manifest: expected.clone() };
        copy_into(source, &staged.path, 0)?;
        if validate(&staged.path)? != staged.manifest {
            return Err("package changed");
        }
        Ok(staged)
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("tether-desktop: plugin staging cleanup: {error}");
        }
    }
}

pub fn uninstall(id: &str, plugins_root: &Path) -> Result<(), &'static str> {
    if !manifest::valid_id(id) {
        return Err("malformed");
    }
    let _lock = lock_packages(plugins_root)?;
    if !recover_updates(plugins_root)? {
        return Err("update cleanup required");
    }
    let canonical = plugins_root.join(id);
    let dest = if std::fs::symlink_metadata(&canonical).is_ok() {
        canonical
    } else {
        installation(plugins_root, id).ok_or("missing")?
    };
    let meta = std::fs::symlink_metadata(&dest).map_err(|_| "missing")?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err("forbidden");
    }
    std::fs::remove_dir_all(&dest).map_err(|_| "unreadable")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_plugins::fixtures::{sample_manifest, scratch, write_package};
    use crate::web_plugins::package::load;

    #[test]
    fn a_package_installs_once_and_registers_its_panel() {
        let root = scratch();
        let source = root.join("src");
        write_package(&source, &sample_manifest(r#", "symbol":"hammer""#), "<p></p>");
        let plugins = root.join("plugins");
        let plugin = install(&source, &plugins).unwrap();
        assert_eq!(plugin.metadata().id, "dev.example.jobs");
        assert_eq!(plugin.metadata().symbol, "hammer");
        assert!(plugin.accessory().is_some());
        assert_eq!(plugin.commands().len(), 1);
        assert!(matches!(install(&source, &plugins), Err("already installed")));
        let loaded = load(&plugins);
        assert_eq!(loaded.len(), 1);
        assert!(uninstall("dev.example.jobs", &plugins).is_ok());
        assert!(load(&plugins).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn concurrent_installers_leave_one_complete_package() {
        let root = scratch();
        let source = root.join("src");
        let plugins = root.join("plugins");
        write_package(&source, &sample_manifest(""), "<p></p>");
        let start = std::sync::Barrier::new(8);
        let outcomes = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        install(&source, &plugins).map(|_| ())
                    })
                })
                .collect();
            workers.into_iter().map(|worker| worker.join().unwrap()).collect::<Vec<_>>()
        });
        assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
        assert!(
            outcomes
                .iter()
                .filter_map(|result| result.as_ref().err())
                .all(|error| { *error == "already installed" })
        );
        assert_eq!(load(&plugins).len(), 1);
        assert_eq!(std::fs::read_dir(&plugins).unwrap().count(), 2); // package and lock
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn updating_keeps_preferences_and_grants_and_replaces_all_old_assets() {
        use crate::plugins::Store;
        let root = scratch();
        let source = root.join("source");
        let plugins = root.join("Plugins");
        let id = "dev.example.jobs";
        write_package(&source, &sample_manifest(""), "old");
        std::fs::write(source.join("obsolete.css"), "old asset").unwrap();
        install(&source, &plugins).unwrap();
        let preferences = root.join("plugins.json");
        let mut store = Store::open(&preferences);
        store.set_enabled(id, false).unwrap();
        store.set(id, "group", "machine").unwrap();
        store.set(id, crate::plugins::POPUP_SIZE_KEY, "[460,240]").unwrap();
        store.grant_network(id, &["http://127.0.0.1:9/old".into()]).unwrap();
        let saved = std::fs::read(&preferences).unwrap();
        std::fs::remove_file(source.join("obsolete.css")).unwrap();
        let manifest = sample_manifest(
            r#", "permissions":["storage.plugin","network"],
            "networkURLs":["http://127.0.0.1:9/old","http://127.0.0.1:9/new"]"#,
        );
        write_package(&source, &manifest, "new");
        assert_eq!(update(id, &source, &plugins).unwrap().declared().network_urls.len(), 2);
        assert_eq!(
            std::fs::read_to_string(plugins.join(id).join("web/index.html")).unwrap(),
            "new"
        );
        assert!(!plugins.join(id).join("obsolete.css").exists());
        assert_eq!(std::fs::read(&preferences).unwrap(), saved);
        let mut store = Store::open(&preferences);
        assert!(!store.is_enabled(id));
        assert_eq!(store.get(id, "group").as_deref(), Some("machine"));
        assert_eq!(store.get(id, crate::plugins::POPUP_SIZE_KEY).as_deref(), Some("[460,240]"));
        store.set_enabled(id, true).unwrap();
        assert!(store.network_allowed(id, "http://127.0.0.1:9/old"));
        assert!(!store.network_allowed(id, "http://127.0.0.1:9/new"));
        assert_eq!(load(&plugins).len(), 1);
        assert_eq!(std::fs::read_dir(&plugins).unwrap().count(), 2);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_wrong_id_or_invalid_update_leaves_the_installed_package_unchanged() {
        let root = scratch();
        let source = root.join("source");
        let plugins = root.join("plugins");
        let id = "dev.example.jobs";
        write_package(&source, &sample_manifest(""), "old");
        install(&source, &plugins).unwrap();
        let other = sample_manifest("").replace(id, "dev.example.other");
        write_package(&source, &other, "wrong");
        assert_eq!(update(id, &source, &plugins).err(), Some("different plugin"));
        write_package(&source, &sample_manifest(""), "unsafe");
        std::fs::write(source.join("payload.dylib"), "native").unwrap();
        assert_eq!(update(id, &source, &plugins).err(), Some("forbidden"));
        assert_eq!(
            std::fs::read_to_string(plugins.join(id).join("web/index.html")).unwrap(),
            "old"
        );
        assert_eq!(std::fs::read_dir(&plugins).unwrap().count(), 2);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_publication_failure_restores_the_old_package() {
        let root = scratch();
        let installed = root.join("dev.example.jobs");
        write_package(&installed, &sample_manifest(""), "old");
        let _lock = lock_packages(&root).unwrap();
        assert_eq!(replace_package(&root.join("missing-stage"), &installed), Err("unreadable"));
        assert_eq!(std::fs::read_to_string(installed.join("web/index.html")).unwrap(), "old");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
        drop(_lock);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn interrupted_legacy_updates_are_recovered_before_discovery() {
        let root = scratch();
        let plugins = root.join("plugins");
        let legacy = plugins.join("EC03423C-D8FD-44BB-A27C-88FF2860AC32");
        let id = "dev.example.jobs";
        write_package(&legacy, &sample_manifest(""), "old");
        let source = root.join("source");
        write_package(&source, &sample_manifest(""), "new");
        update(id, &source, &plugins).unwrap();
        assert_eq!(std::fs::read_to_string(legacy.join("web/index.html")).unwrap(), "new");
        let backup = plugins.join(format!(
            "{BACKUP}EC03423C-D8FD-44BB-A27C-88FF2860AC32--{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::rename(&legacy, &backup).unwrap();
        assert_eq!(load(&plugins).len(), 1);
        assert!(!backup.exists());
        assert_eq!(std::fs::read_to_string(legacy.join("web/index.html")).unwrap(), "new");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_staging_directory_left_by_a_crash_is_swept_and_a_fresh_one_is_not() {
        let root = scratch();
        let stale = root.join(format!("{STAGING}{}", uuid::Uuid::new_v4()));
        let fresh = root.join(format!("{STAGING}{}", uuid::Uuid::new_v4()));
        let unrelated = root.join(format!("{STAGING}notes"));
        for dir in [&stale, &fresh, &unrelated] {
            std::fs::create_dir(dir).unwrap();
            std::fs::write(dir.join("manifest.json"), "{").unwrap();
        }
        let long_ago = std::time::SystemTime::now() - 2 * STALE_STAGING;
        for dir in [&stale, &unrelated] {
            File::open(dir).unwrap().set_modified(long_ago).unwrap();
        }
        assert!(load(&root).is_empty());
        assert!(!stale.exists());
        assert!(fresh.exists() && unrelated.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recovery_keeps_the_published_version_when_backup_cleanup_was_interrupted() {
        for partial_cleanup in [false, true] {
            let root = scratch();
            let id = "dev.example.jobs";
            let installed = root.join(id);
            write_package(&installed, &sample_manifest(""), "old");
            let backup = root.join(format!("{BACKUP}{id}--{}", uuid::Uuid::new_v4()));
            std::fs::rename(&installed, &backup).unwrap();
            write_package(&installed, &sample_manifest(""), "new");
            if partial_cleanup {
                std::fs::remove_file(backup.join("manifest.json")).unwrap();
            }
            assert_eq!(load(&root).len(), 1);
            assert_eq!(std::fs::read_to_string(installed.join("web/index.html")).unwrap(), "new");
            assert!(!backup.exists());
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn concurrent_discovery_never_observes_a_half_published_update() {
        let root = scratch();
        let plugins = root.join("plugins");
        let source = root.join("source");
        write_package(&source, &sample_manifest(""), "old");
        install(&source, &plugins).unwrap();
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for writer in [false, false, true, true] {
                let (start, source, plugins) = (&start, &source, &plugins);
                scope.spawn(move || {
                    start.wait();
                    for _ in 0..10 {
                        if writer {
                            update("dev.example.jobs", source, plugins).unwrap();
                        } else {
                            assert_eq!(load(plugins).len(), 1);
                        }
                    }
                });
            }
        });
        std::fs::remove_dir_all(root).unwrap();
    }
}
