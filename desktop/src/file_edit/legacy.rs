//! Drafts the SwiftUI build left in its own editing root, brought over once
//! each and asked about whatever they hold.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use tether_desktop_core::library::swift_date;
use uuid::Uuid;

use super::RECORD;
use super::record::{
    LegacyRecord, LocalVersion, Record, RemoteVersion, Temporary, create_private, file_name,
    private_dir, read_no_follow,
};

/// `roots` are the host's, the one a recovered draft goes to first.
pub(super) fn recover_legacy(root: &Path, roots: &[PathBuf]) -> io::Result<()> {
    if !root.is_dir() {
        return Ok(());
    }
    let mut result = Ok(());
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json")
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        if let Err(error) = recover_draft(root, roots, &path) {
            result = Err(error);
        }
    }
    result
}

fn recover_draft(root: &Path, roots: &[PathBuf], metadata: &Path) -> io::Result<()> {
    let destination = roots.first().ok_or_else(|| io::Error::other("No editing root."))?;
    let (draft, folder) = read_draft(metadata)?;
    let receipt = destination.join(format!(".recovered-{folder}"));
    if roots.iter().any(|root| root.join(format!(".recovered-{folder}")).is_file()) {
        return Ok(());
    }
    let directory = destination.join(folder.to_string());
    let source_directory = root.join(&draft.folder);
    if !fs::symlink_metadata(&source_directory)?.is_dir() {
        return Err(io::Error::other("Invalid editing copy directory."));
    }
    let source_path = source_directory.join(&draft.local_name);
    let mut source = read_no_follow(&source_path)?;
    let info = source.metadata()?;
    let stamp = LocalVersion::of(&info)?;
    if unchanged(&draft, &info, stamp)? {
        return Ok(());
    }
    if roots.iter().any(|root| root.join(folder.to_string()).join(RECORD).is_file()) {
        private_dir(destination)?;
        File::create(&receipt)?.sync_all()?;
        return Ok(());
    }
    refuse_duplicate(roots, &draft)?;
    copy_draft(&mut source, &source_path, stamp, &directory, draft)?;
    File::create(&receipt)?.sync_all()
}

/// The draft's record at `metadata`, and the folder it names, when both
/// are what a SwiftUI build writes.
fn read_draft(metadata: &Path) -> io::Result<(LegacyRecord, Uuid)> {
    let draft: LegacyRecord = serde_json::from_slice(&fs::read(metadata)?)?;
    let folder = Uuid::parse_str(&draft.folder).map_err(io::Error::other)?;
    if metadata.file_stem().and_then(|name| name.to_str()) != Some(&draft.folder)
        || !file_name(&draft.local_name)
        || !draft.path.starts_with('/')
    {
        return Err(io::Error::other("Invalid editing copy record."));
    }
    Ok((draft, folder))
}

/// The draft is still as it was opened: nothing in it to recover.
fn unchanged(draft: &LegacyRecord, info: &fs::Metadata, stamp: LocalVersion) -> io::Result<bool> {
    // Foundation stores Date relative to 2001. Compare within the rounding
    // error of its double-precision conversion from a filesystem timestamp.
    Ok(stamp.size == draft.local_size
        && (swift_date(info.modified()?) - draft.local_modified).abs() < 0.000_000_5)
}

/// Refuses a draft whose file already has a copy of this build's.
fn refuse_duplicate(roots: &[PathBuf], draft: &LegacyRecord) -> io::Result<()> {
    for entry in roots.iter().flat_map(|root| fs::read_dir(root).into_iter().flatten()) {
        let entry = entry?;
        if let Ok(data) = fs::read(entry.path().join(RECORD))
            && let Ok(record) = serde_json::from_slice::<Record>(&data)
            && record.path == draft.path
        {
            return Err(io::Error::other(format!(
                "“{}” also has a GPUI copy. The older draft is still in Editing.",
                draft.local_name
            )));
        }
    }
    Ok(())
}

/// The draft's bytes, read from `source` at `path` while it stays `stamp`,
/// into a copy of their own in `directory`, with a record.
fn copy_draft(
    source: &mut File,
    path: &Path,
    stamp: LocalVersion,
    directory: &Path,
    draft: LegacyRecord,
) -> io::Result<()> {
    private_dir(directory)?;
    let temporary = Temporary::new(directory);
    let mut copy = create_private(&temporary.0)?;
    io::copy(source, &mut copy)?;
    if LocalVersion::of(&source.metadata()?)? != stamp || LocalVersion::read(path)? != stamp {
        return Err(io::Error::other("The older copy changed while it was being recovered."));
    }
    copy.sync_all()?;
    let local = directory.join(&draft.local_name);
    fs::rename(&temporary.0, &local)?;
    let remote = RemoteVersion { size: draft.size, modified: draft.modified };
    // A recovered draft is asked about whatever it holds.
    let recovered =
        Record::new(draft.path, draft.local_name, LocalVersion::read(&local)?, remote, None);
    Record { legacy: true, ..recovered }.save(directory)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::file_edit::tests::TestDirectory;

    /// A SwiftUI editing root with one draft in it, still as it was opened.
    fn legacy_draft(root: &Path) -> (PathBuf, Uuid, PathBuf) {
        let folder = Uuid::new_v4();
        let legacy = root.join("Editing");
        let swift_folder = folder.to_string().to_ascii_uppercase();
        let source_directory = legacy.join(&swift_folder);
        fs::create_dir_all(&source_directory).unwrap();
        let original = source_directory.join("document.txt");
        fs::write(&original, b"old").unwrap();
        let old = fs::metadata(&original).unwrap();
        fs::write(
            legacy.join(format!("{swift_folder}.json")),
            json!({
                "path": "/remote/document.txt",
                "name": "document.txt",
                "folder": swift_folder,
                "localName": "document.txt",
                "size": 3,
                "modified": 100,
                "localSize": 3,
                "localModified": swift_date(old.modified().unwrap()),
            })
            .to_string(),
        )
        .unwrap();
        (legacy, folder, original)
    }

    #[test]
    fn a_draft_recovered_under_an_older_root_is_not_recovered_again() {
        let root = TestDirectory::new();
        let (legacy, folder, original) = legacy_draft(&root.0);
        fs::write(&original, b"unsent changes").unwrap();
        let older = root.0.join("Editing GPUI/profile");
        let host = root.0.join("Editing GPUI/host");
        recover_legacy(&legacy, std::slice::from_ref(&older)).unwrap();
        assert!(older.join(folder.to_string()).join(RECORD).is_file());
        // Still waiting under the older root: one copy, not two.
        recover_legacy(&legacy, &[host.clone(), older.clone()]).unwrap();
        assert!(!host.join(folder.to_string()).exists());
        // Dealt with there, and its receipt is still what says so.
        fs::remove_dir_all(older.join(folder.to_string())).unwrap();
        recover_legacy(&legacy, &[host.clone(), older]).unwrap();
        assert!(!host.join(folder.to_string()).exists());
    }

    #[test]
    fn migration_preserves_an_unsent_legacy_draft_and_imports_it_only_once() {
        let root = TestDirectory::new();
        let (legacy, folder, original) = legacy_draft(&root.0);
        let destination = root.0.join("Editing GPUI");
        let roots = std::slice::from_ref(&destination);
        recover_legacy(&legacy, roots).unwrap();
        assert!(!destination.exists());

        fs::write(&original, b"unsent changes").unwrap();
        recover_legacy(&legacy, roots).unwrap();
        let directory = destination.join(folder.to_string());
        let record: Record =
            serde_json::from_slice(&fs::read(directory.join(RECORD)).unwrap()).unwrap();
        assert!(record.legacy);
        assert_eq!(record.remote.modified, Some(100));
        assert_eq!(record.path, "/remote/document.txt");
        assert_eq!(fs::read(record.copy(&directory)).unwrap(), b"unsent changes");
        assert_eq!(fs::read(&original).unwrap(), b"unsent changes");

        fs::remove_dir_all(directory).unwrap();
        recover_legacy(&legacy, roots).unwrap();
        assert_eq!(fs::read_dir(destination).unwrap().count(), 1);
    }
}
