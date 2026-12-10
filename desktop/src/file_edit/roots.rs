//! Where the copies live: each host's root under the editing directory,
//! the records in it, and letting go of a copy or what it set aside.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Weak;

use cordis_desktop_core::history::Target;
use cordis_desktop_core::library::hex;
use cordis_desktop_core::sync::lock;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::record::{Aside, LocalVersion, Record, file_name};
use super::{EDITORS, RECORD, SET_ASIDE, describe};
use crate::files_shelf::directory_bytes;

/// Every host's edit copies.
fn editing(support: &Path) -> PathBuf {
    support.join("Editing GPUI")
}

/// Where the edit copies are: what Settings ▸ Files shows.
pub(super) fn support() -> Option<PathBuf> {
    #[cfg(windows)]
    return dirs::data_local_dir().map(|path| path.join("Cordis"));
    #[cfg(not(windows))]
    cordis_desktop_core::storage::support_dir()
}

pub(crate) fn editing_location() -> Option<PathBuf> {
    support().map(|support| editing(&support))
}

/// What the edit copies take on disk. Shown, never cleared by hand: a copy
/// goes once it is written back and its editor has quit. Walks the
/// directory: not for the window's thread.
pub(crate) fn editing_bytes() -> u64 {
    editing_location().map_or(0, |directory| directory_bytes(&directory))
}

/// Where a host's copies live, and where a build that named the root for
/// the host's whole profile put them.
pub(super) fn roots(support: &Path, target: &Target) -> Option<(PathBuf, PathBuf)> {
    let editing = editing(support);
    let profile = Sha256::digest(serde_json::to_vec(target).ok()?);
    let host = Sha256::digest(target.host.as_bytes());
    Some((editing.join(format!("host-{}", hex(&host))), editing.join(hex(&profile))))
}

/// What a folder under the editing directory is to the hosts this machine knows.
#[derive(Debug, PartialEq, Eq)]
enum Standing {
    /// A host's own root, named for its id.
    Host,
    /// Named for a host's profile as it is now, or scanned by an editor.
    Current,
    /// Named for a profile no host has now, so never scanned: `unsent` of
    /// its copies hold an edit not written back.
    Stranded { unsent: usize },
    /// Holds no record.
    Empty,
}

/// `current` are the roots something still scans besides the hosts' own.
fn standing(root: &Path, current: &HashSet<PathBuf>) -> Standing {
    if root.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("host-"))
    {
        return Standing::Host;
    }
    if current.contains(root) {
        return Standing::Current;
    }
    let records = records_in(root);
    if records.is_empty() {
        return Standing::Empty;
    }
    let unsent = records.iter().filter(|(directory, record)| holds_unsent(directory, record));
    Standing::Stranded { unsent: unsent.count() }
}

/// Removes the stranded roots with nothing unsent, and says how many copies
/// the others hold and which comes first. One with an unsent edit is left
/// as it is: neither removed nor sent anywhere. A root a live editor scans
/// is current whatever `current` says, and none starts scanning meanwhile.
fn sweep_stranded(editing: &Path, current: &HashSet<PathBuf>) -> Option<(usize, PathBuf)> {
    let editors = lock(&EDITORS);
    let mut current = current.clone();
    current.extend(editors.values().filter_map(Weak::upgrade).flat_map(|editor| editor.roots()));
    let mut roots: Vec<PathBuf> = fs::read_dir(editing)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect();
    roots.sort();
    let mut stranded: Option<(usize, PathBuf)> = None;
    for root in roots {
        match standing(&root, &current) {
            Standing::Stranded { unsent: 0 } => remove_stranded(&root),
            Standing::Stranded { unsent } => match &mut stranded {
                Some((count, _)) => *count += unsent,
                None => stranded = Some((unsent, root)),
            },
            _ => {}
        }
    }
    stranded
}

/// Each copy in `root` that is still as it was sent and that no editor
/// was opened on, then the root if that leaves it empty. Anything else in
/// it stays: an app given a copy may still have it open, and nothing here
/// can tell that it quit, so a save could still land in it.
fn remove_stranded(root: &Path) {
    for (directory, record) in records_in(root) {
        if record.editor.is_some() {
            continue;
        }
        match LocalVersion::read(&record.copy(&directory)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => forget(&directory, &record),
            Ok(stamp) if !record.unsent(stamp) => {
                if let Err(error) = remove_copy(&directory, &record) {
                    eprintln!("cordis-desktop: edit copies: {error}");
                }
            }
            _ => {}
        }
    }
    let _ = fs::remove_dir(root);
}

/// Edit copies a change of profile left under a root nothing scans: how
/// many hold an edit not written back, and the first such root. Those with
/// nothing unsent are removed. `targets` are the hosts' profiles as they
/// are now. Walks the directory: not for the window's thread.
pub(crate) fn stranded_edits(targets: &[Target]) -> Option<(usize, PathBuf)> {
    let support = support()?;
    let current = targets.iter().filter_map(|target| roots(&support, target)).map(|(_, root)| root);
    sweep_stranded(&editing(&support), &current.collect())
}

/// The records in `root`, each with its copy's folder.
pub(super) fn records_in(root: &Path) -> Vec<(PathBuf, Record)> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let directory = entry.path();
            Uuid::parse_str(directory.file_name()?.to_str()?).ok()?;
            if !entry.file_type().ok()?.is_dir() {
                return None;
            }
            let data = fs::read(directory.join(RECORD)).ok()?;
            let record: Record = serde_json::from_slice(&data).ok()?;
            (record.path.starts_with('/') && file_name(&record.name)).then_some((directory, record))
        })
        .collect()
}

/// The copy in `directory` holds what the far side has not been sent, or
/// cannot be read to tell.
pub(super) fn holds_unsent(directory: &Path, record: &Record) -> bool {
    match LocalVersion::read(&record.copy(directory)) {
        Ok(stamp) => record.unsent(stamp),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            record.aside == Some(Aside::Offered)
        }
        Err(_) => true,
    }
}

/// Lets go of what a pull set aside. The record says so first: bytes left
/// behind are a stale set-aside, which the next pull clears.
pub(super) fn drop_aside(directory: &Path, record: &mut Record) -> Result<(), String> {
    record.aside = None;
    record.save(directory).map_err(describe)?;
    match fs::remove_file(directory.join(SET_ASIDE)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(describe(error)),
        _ => Ok(()),
    }
}

/// Lets go of a record whose copy is gone. Anything else in its folder
/// stays, bytes set aside to be offered among it.
pub(super) fn forget(directory: &Path, record: &Record) {
    if record.aside != Some(Aside::Offered) {
        let _ = fs::remove_file(directory.join(SET_ASIDE));
    }
    let _ = fs::remove_file(directory.join(RECORD));
    let _ = fs::remove_dir(directory);
}

/// Removes only the copy we created, and what a clean pull set aside.
/// Leaves anything else an editor kept nearby.
pub(super) fn remove_copy(directory: &Path, record: &Record) -> Result<(), String> {
    fs::remove_file(record.copy(directory)).map_err(describe)?;
    fs::remove_file(directory.join(RECORD)).map_err(describe)?;
    if record.aside != Some(Aside::Offered) {
        let _ = fs::remove_file(directory.join(SET_ASIDE));
    }
    let _ = fs::remove_dir(directory);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::*;
    use crate::file_edit::record::EditorApplication;
    use crate::file_edit::tests::{TestDirectory, editor, kept};

    #[test]
    fn roots_under_the_editing_directory_are_told_apart() {
        let support = TestDirectory::new();
        let target = |profile: &str| {
            serde_json::from_value::<Target>(
                json!({"host": "lab", "scope": "local", "profile": profile}),
            )
            .unwrap()
        };
        let (host, current) = roots(&support.0, &target("port 22")).unwrap();
        let (_, unsent) = roots(&support.0, &target("port 2200")).unwrap();
        let (_, clean) = roots(&support.0, &target("port 2222")).unwrap();
        let empty = editing(&support.0).join("empty");
        fs::create_dir_all(&empty).unwrap();
        kept(&host, b"sent", true);
        kept(&current, b"sent", true);
        kept(&unsent, b"sent", false);
        kept(&unsent, b"sent", true);
        kept(&clean, b"sent", false);
        let known = HashSet::from([current.clone()]);
        assert_eq!(standing(&host, &known), Standing::Host);
        assert_eq!(standing(&current, &known), Standing::Current);
        assert_eq!(standing(&unsent, &known), Standing::Stranded { unsent: 1 });
        assert_eq!(standing(&clean, &known), Standing::Stranded { unsent: 0 });
        assert_eq!(standing(&empty, &known), Standing::Empty);
    }

    #[tokio::test]
    async fn only_stranded_roots_with_nothing_unsent_are_removed() {
        let support = TestDirectory::new();
        let editing = editing(&support.0);
        let host = editing.join(format!("host-{}", hex(&Sha256::digest(b"lab"))));
        let current = editing.join("current");
        let unsent = editing.join("unsent");
        let clean = editing.join("clean");
        let copies = [
            kept(&host, b"sent", false),
            kept(&current, b"sent", false),
            kept(&unsent, b"sent", false),
            kept(&unsent, b"sent", true),
            kept(&unsent, b"sent", true),
        ];
        kept(&clean, b"sent", false);
        kept(&clean, b"sent", false);
        // Opened in an app nobody can say has quit: an edit could still land in it.
        let opened = editing.join("opened");
        let held = kept(&opened, b"sent", false);
        let mut record: Record =
            serde_json::from_slice(&fs::read(held.join(RECORD)).unwrap()).unwrap();
        record.editor = Some(EditorApplication { bundle: "app.editor".into(), seen: true });
        record.save(&held).unwrap();
        fs::write(editing.join(".recovered-somewhere"), b"").unwrap();
        let found = sweep_stranded(&editing, &HashSet::from([current.clone()]));
        assert_eq!(found, Some((2, unsent.clone())));
        assert!(!clean.exists());
        assert!(held.join("document.txt").is_file());
        for directory in copies {
            assert!(directory.join("document.txt").is_file());
            assert!(directory.join(RECORD).is_file());
        }
        // A root a live editor scans is its own, whatever the library says.
        let stray = editing.join("stray");
        kept(&stray, b"sent", false);
        let mut live = editor(&host);
        live.older = Mutex::new(vec![stray.clone()]);
        let live = Arc::new(live);
        EDITORS.lock().unwrap().insert(host.clone(), Arc::downgrade(&live));
        assert_eq!(sweep_stranded(&editing, &HashSet::new()), Some((2, unsent)));
        assert!(stray.is_dir());
        EDITORS.lock().unwrap().remove(&host);
    }

    #[test]
    fn the_edit_copies_measured_are_every_hosts() {
        let support = TestDirectory::new();
        let target: Target =
            serde_json::from_value(json!({"host": "lab", "scope": "local", "profile": "port 22"}))
                .unwrap();
        let (root, older) = roots(&support.0, &target).unwrap();
        assert!(root.starts_with(editing(&support.0)) && older.starts_with(editing(&support.0)));
        assert_eq!(directory_bytes(&editing(&support.0)), 0);
        for (directory, bytes) in [(root.join("one"), &b"unsent"[..]), (older.join("two"), b"edit")]
        {
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join("copy"), bytes).unwrap();
        }
        assert_eq!(directory_bytes(&editing(&support.0)), 10);
        assert!(editing_location().unwrap().ends_with("Cordis/Editing GPUI"));
    }
}
