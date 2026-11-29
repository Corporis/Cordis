//! Fixtures the file-edit tests share, and the tests that run a copy
//! through a real file connection to this machine.

use std::fs::DirBuilder;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

use sha2::{Digest, Sha256};
use tether_core::{Local, TerminalSession};

use super::*;
use crate::file_edit::remote::save_copy;

pub(super) struct TestDirectory(pub(super) PathBuf);

impl TestDirectory {
    pub(super) fn new() -> Self {
        let path = std::env::temp_dir().join(format!("tether-edit-test-{}", Uuid::new_v4()));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn editor(root: &Path) -> Editor {
    Editor {
        root: root.to_owned(),
        older: Mutex::default(),
        legacy_root: None,
        local: false,
        label: "Test host".into(),
        ui: EditUi::closed(),
        runtime: Handle::current(),
        connections: Mutex::default(),
        problem: Mutex::default(),
        changes: tokio::sync::Mutex::new(()),
        wake: tokio::sync::Notify::new(),
    }
}

/// The file connection of a shell on this machine, where one can be had.
async fn local_files() -> Option<(Arc<TerminalSession>, Arc<RemoteFiles>)> {
    let session = Arc::new(Local::new().open().await.unwrap());
    match session.connection().unwrap().files().await {
        Ok(files) => Some((session, Arc::new(files))),
        Err(error) => {
            assert!(std::env::var_os("TETHER_REQUIRE_SFTP").is_none(), "{error}");
            eprintln!("skipping: {error}");
            None
        }
    }
}

/// A file on the far side and a copy of it in a folder of its own.
struct Opened {
    original: PathBuf,
    directory: PathBuf,
    local: PathBuf,
    record: Record,
}

async fn opened(root: &Path, files: &RemoteFiles) -> Opened {
    let far = root.join("far");
    fs::create_dir(&far).unwrap();
    let original = far.join("remote.txt");
    fs::write(&original, b"original").unwrap();
    let directory = root.join(Uuid::new_v4().to_string());
    fs::create_dir(&directory).unwrap();
    let local = directory.join("document.txt");
    let path = original.to_str().unwrap().to_owned();
    let remote = version(files, &path).await.unwrap().unwrap();
    download(files, &path, &local, remote).await.unwrap();
    let record = Record {
        path,
        name: "document.txt".into(),
        local: LocalVersion::read(&local).unwrap(),
        remote,
        hash: Some(Content::read(&local).unwrap().hash),
        ..Record::blank()
    };
    record.save(&directory).unwrap();
    Opened { original, directory, local, record }
}

fn saved(directory: &Path) -> Record {
    serde_json::from_slice(&fs::read(directory.join(RECORD)).unwrap()).unwrap()
}

/// A record of a copy that is there, as an editor left it.
pub(super) fn kept(root: &Path, bytes: &[u8], edited: bool) -> PathBuf {
    let directory = root.join(Uuid::new_v4().to_string());
    fs::create_dir_all(&directory).unwrap();
    let local = directory.join("document.txt");
    fs::write(&local, bytes).unwrap();
    Record {
        path: "/remote/document.txt".into(),
        name: "document.txt".into(),
        local: LocalVersion::read(&local).unwrap(),
        ..Record::blank()
    }
    .save(&directory)
    .unwrap();
    if edited {
        fs::write(&local, b"an edit not yet sent").unwrap();
    }
    directory
}

/// Writes `bytes` into `path` in place and puts its time back: the stamp
/// it had, which is returned.
pub(super) fn keep_stamp(path: &Path, bytes: &[u8]) -> LocalVersion {
    let stamp = LocalVersion::read(path).unwrap();
    let modified = fs::metadata(path).unwrap().modified().unwrap();
    fs::write(path, bytes).unwrap();
    File::options().write(true).open(path).unwrap().set_modified(modified).unwrap();
    assert_eq!(LocalVersion::read(path).unwrap(), stamp);
    stamp
}

fn allow(directory: &Path, mode: u32) {
    fs::set_permissions(directory, fs::Permissions::from_mode(mode)).unwrap();
}

#[tokio::test]
async fn a_clean_pull_leaves_nothing_set_aside_after_the_next_sync() {
    let root = TestDirectory::new();
    let Some((session, files)) = local_files().await else { return };
    let Opened { original, directory, local, mut record } = opened(&root.0, &files).await;
    let editor = editor(&root.0);
    let mut held = Held::default();
    fs::write(&original, b"changed on the far side").unwrap();
    assert_eq!(editor.sync(&files, &directory, &mut record, &mut held).await, Ok(true));
    assert_eq!(fs::read(&local).unwrap(), b"changed on the far side");
    assert_eq!(fs::read(directory.join(SET_ASIDE)).unwrap(), b"original");
    assert_eq!(saved(&directory).aside, Some(Aside::Pending));
    assert_eq!(saved(&directory).hash, Some(Content::read(&local).unwrap().hash));
    // The next look finds the copy as the pull left it.
    assert_eq!(editor.sync(&files, &directory, &mut record, &mut held).await, Ok(true));
    assert!(!directory.join(SET_ASIDE).exists());
    assert_eq!(saved(&directory).aside, None);
    session.close_in_place();
}

#[tokio::test]
async fn a_copy_changed_under_the_same_stamp_is_asked_about() {
    let root = TestDirectory::new();
    let Some((session, files)) = local_files().await else { return };
    let Opened { original, directory, local, mut record } = opened(&root.0, &files).await;
    fs::write(&original, b"changed on the far side").unwrap();
    keep_stamp(&local, b"ORIGINAL");
    let editor = editor(&root.0);
    let mut held = Held::default();
    let asked = Err("The question could not be asked.".to_owned());
    assert_eq!(editor.sync(&files, &directory, &mut record, &mut held).await, asked);
    assert_eq!(fs::read(&local).unwrap(), b"ORIGINAL");
    assert!(saved(&directory).edited);
    // Asked again, never pulled: the same at a later look, and after a restart.
    held.retries.clear();
    let mut reread = saved(&directory);
    assert_eq!(editor.sync(&files, &directory, &mut reread, &mut held).await, asked);
    assert_eq!(fs::read(&local).unwrap(), b"ORIGINAL");
    // Kept beside the original, the edit is what goes.
    let mut deferred = Deferred::new();
    let stamp = LocalVersion::read(&local).unwrap();
    let current = version(&files, &reread.path).await.unwrap();
    settle(&files, &directory, &mut reread, &mut deferred, (stamp, current, None), Some(0))
        .await
        .unwrap();
    assert_eq!(fs::read(&reread.path).unwrap(), b"ORIGINAL");
    assert!(!saved(&directory).edited);
    session.close_in_place();
}

/// The far side's file replaced under the same name, size and time, as
/// `cp -p`, `rsync -t` or a write in the same second leave it.
fn replace_keeping_stamp(path: &Path, bytes: &[u8]) {
    let modified = fs::metadata(path).unwrap().modified().unwrap();
    assert_eq!(fs::metadata(path).unwrap().len(), bytes.len() as u64);
    let staged = path.with_extension("new");
    fs::write(&staged, bytes).unwrap();
    File::options().write(true).open(&staged).unwrap().set_modified(modified).unwrap();
    fs::rename(&staged, path).unwrap();
}

#[tokio::test]
async fn a_kept_copy_opened_again_shows_a_file_replaced_under_the_same_stamp() {
    let root = TestDirectory::new();
    let Some((session, files)) = local_files().await else { return };
    let Opened { original, directory, local, mut record } = opened(&root.0, &files).await;
    let before = version(&files, &record.path).await.unwrap();
    replace_keeping_stamp(&original, b"REPLACED");
    assert_eq!(version(&files, &record.path).await.unwrap(), before, "the stamp says nothing");
    let editor = editor(&root.0);
    assert_eq!(editor.refresh_kept(&files, &directory, &mut record).await, Ok(()));
    assert_eq!(fs::read(&local).unwrap(), b"REPLACED");
    assert_eq!(saved(&directory).hash, Some(Content::read(&local).unwrap().hash));
    // In step again: opening once more changes nothing.
    assert_eq!(editor.refresh_kept(&files, &directory, &mut record).await, Ok(()));
    assert_eq!(fs::read(&local).unwrap(), b"REPLACED");
    session.close_in_place();
}

#[tokio::test]
async fn an_edit_is_not_sent_over_a_file_replaced_under_the_same_stamp() {
    let root = TestDirectory::new();
    let Some((session, files)) = local_files().await else { return };
    let Opened { original, directory, local, mut record } = opened(&root.0, &files).await;
    replace_keeping_stamp(&original, b"REPLACED");
    fs::write(&local, b"an edit").unwrap();
    let editor = editor(&root.0);
    let asked = Err("The question could not be asked.".to_owned());
    assert_eq!(editor.refresh_kept(&files, &directory, &mut record).await, asked);
    assert_eq!(fs::read(&original).unwrap(), b"REPLACED");
    assert_eq!(fs::read(&local).unwrap(), b"an edit");
    session.close_in_place();
}

#[tokio::test]
async fn bytes_set_aside_survive_a_restart_and_are_offered() {
    let root = TestDirectory::new();
    let Some((session, files)) = local_files().await else { return };
    let Opened { original, directory, local, mut record } = opened(&root.0, &files).await;
    // What an editor wrote as a pull wrote over it, kept as the pull left it.
    fs::write(directory.join(SET_ASIDE), b"an edit written over").unwrap();
    record.aside = Some(Aside::Offered);
    record.save(&directory).unwrap();
    drop(record);

    let restarted = editor(&root.0);
    let (found, mut record) = restarted.records().pop().unwrap();
    assert_eq!(found, directory);
    let mut held = Held::default();
    let asked = Err("The question could not be asked.".to_owned());
    assert_eq!(restarted.sync(&files, &directory, &mut record, &mut held).await, asked);
    assert!(directory.join(SET_ASIDE).is_file());
    assert_eq!(fs::read(&original).unwrap(), b"original");

    let dialog = conflict_dialog(&record, "Test host", true);
    let titles: Vec<_> = dialog.actions.iter().map(|action| action.title.as_str()).collect();
    assert_eq!(titles, ["Save as Copy", "Discard My Changes", "Later"]);
    let stamp = LocalVersion::read(&local).unwrap();
    let current = version(&files, &record.path).await.unwrap();
    let mut deferred = Deferred::new();
    settle(&files, &directory, &mut record, &mut deferred, (stamp, current, None), Some(0))
        .await
        .unwrap();
    let beside = original.with_file_name("remote edited.txt");
    assert_eq!(fs::read(&beside).unwrap(), b"an edit written over");
    assert_eq!(fs::read(&original).unwrap(), b"original");
    assert!(!directory.join(SET_ASIDE).exists());
    let after = saved(&directory);
    assert_eq!((after.aside, after.path), (None, record.path.clone()));
    // Nothing else is waiting: the copy still matches the far side.
    held.retries.clear();
    assert_eq!(restarted.sync(&files, &directory, &mut record, &mut held).await, Ok(true));
    assert_eq!(fs::read(&local).unwrap(), b"original");
    session.close_in_place();
}

#[tokio::test]
async fn a_changed_profile_keeps_the_hosts_copies() {
    let support = TestDirectory::new();
    let target = |host: &str, profile: &str| {
        serde_json::from_value::<Target>(
            json!({"host": host, "scope": "local", "profile": profile}),
        )
        .unwrap()
    };
    let before = target("lab", "port 22");
    let (root, first) = roots(&support.0, &before).unwrap();
    let (same, second) = roots(&support.0, &target("lab", "port 2222")).unwrap();
    assert_eq!(root, same);
    assert_ne!(first, second);
    assert_ne!(roots(&support.0, &target("other", "port 22")).unwrap().0, root);
    // Where the build before this one kept them.
    let digest = Sha256::digest(serde_json::to_vec(&before).unwrap());
    assert_eq!(first, support.0.join("Editing GPUI").join(format!("{digest:x}")));

    let keep = |root: &Path, path: &str| {
        let directory = root.join(Uuid::new_v4().to_string());
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("document.txt"), b"an edit not yet sent").unwrap();
        Record { path: path.into(), ..Record::blank() }.save(&directory).unwrap();
    };
    keep(&first, "/remote/old.txt");
    keep(&root, "/remote/new.txt");
    let mut editor = editor(&root);
    editor.older = Mutex::new(vec![second, first]);
    let mut paths: Vec<_> = editor.records().into_iter().map(|(_, record)| record.path).collect();
    paths.sort();
    assert_eq!(paths, ["/remote/new.txt", "/remote/old.txt"]);
}

#[tokio::test]
async fn a_copy_with_nothing_unsent_goes_when_the_last_terminal_does() {
    let root = TestDirectory::new();
    let keep = |edited: bool, editor: Option<&str>, rested: bool| {
        let directory = root.0.join(Uuid::new_v4().to_string());
        fs::create_dir(&directory).unwrap();
        let local = directory.join("document.txt");
        fs::write(&local, b"as it was sent").unwrap();
        let record = Record {
            local: LocalVersion::read(&local).unwrap(),
            remote: RemoteVersion { size: 14, modified: Some(100) },
            editor: editor.map(|bundle| EditorApplication { bundle: bundle.into(), seen: true }),
            ..Record::blank()
        };
        record.save(&directory).unwrap();
        if edited {
            fs::write(&local, b"an edit not yet sent").unwrap();
        }
        if rested {
            File::options()
                .write(true)
                .open(directory.join(RECORD))
                .unwrap()
                .set_modified(std::time::SystemTime::now() - EDITOR_GRACE * 2)
                .unwrap();
        }
        directory
    };
    let unsent = keep(true, None, true);
    let known = keep(false, Some("app.editor"), true);
    let just_opened = keep(false, None, false);
    let done = keep(false, None, true);
    editor(&root.0).release().await;
    assert_eq!(fs::read(unsent.join("document.txt")).unwrap(), b"an edit not yet sent");
    assert!(unsent.join(RECORD).is_file());
    assert!(known.join("document.txt").is_file());
    assert!(just_opened.join("document.txt").is_file());
    assert!(!done.exists());
}

#[tokio::test]
async fn a_failing_save_is_waited_out_and_tried_at_once_when_the_copy_changes() {
    let root = TestDirectory::new();
    let Some((session, files)) = local_files().await else { return };
    let Opened { original, directory, local, mut record } = opened(&root.0, &files).await;
    let far = original.parent().unwrap();
    let editor = editor(&root.0);
    let mut held = Held::default();
    fs::write(&local, b"edited").unwrap();
    allow(far, 0o555);
    assert!(editor.sync(&files, &directory, &mut record, &mut held).await.is_err());
    assert_eq!(held.retries[&directory].failures, 1);
    // Its time has come, and it fails again: the wait is longer.
    held.retries.get_mut(&directory).unwrap().until = Instant::now();
    assert!(editor.sync(&files, &directory, &mut record, &mut held).await.is_err());
    assert_eq!(held.retries[&directory].failures, 2);
    assert!(held.retries[&directory].until > Instant::now() + POLL);

    // It would work now, and is not tried: nothing moved and the wait is not over.
    allow(far, 0o755);
    assert!(editor.sync(&files, &directory, &mut record, &mut held).await.is_err());
    assert_eq!(fs::read(&original).unwrap(), b"original");
    assert_eq!(held.retries[&directory].failures, 2);

    // Another save is a reason to try at once.
    fs::write(&local, b"edited again").unwrap();
    assert_eq!(editor.sync(&files, &directory, &mut record, &mut held).await, Ok(true));
    assert_eq!(fs::read(&original).unwrap(), b"edited again");
    assert!(held.retries.is_empty());
    session.close_in_place();
}

#[tokio::test]
async fn only_later_puts_a_conflict_off() {
    let root = TestDirectory::new();
    let Some((session, files)) = local_files().await else { return };
    let Opened { original, directory, local, mut record } = opened(&root.0, &files).await;
    let far = original.parent().unwrap();
    fs::write(&original, b"changed on the far side").unwrap();
    fs::write(&local, b"changed here").unwrap();
    let stamp = LocalVersion::read(&local).unwrap();
    let current = version(&files, &record.path).await.unwrap();
    let conflict = (stamp, current, None);
    let mut deferred = Deferred::new();

    // No answer.
    assert!(settle(&files, &directory, &mut record, &mut deferred, conflict, None).await.is_err());
    assert!(deferred.is_empty());
    // Replace, which fails.
    allow(far, 0o555);
    assert!(
        settle(&files, &directory, &mut record, &mut deferred, conflict, Some(1)).await.is_err()
    );
    assert!(deferred.is_empty());
    allow(far, 0o755);
    // Later: not asked again while neither side moves.
    settle(&files, &directory, &mut record, &mut deferred, conflict, Some(3)).await.unwrap();
    assert_eq!(deferred.get(&directory), Some(&conflict));
    let editor = editor(&root.0);
    let mut held = Held { deferred, ..Held::default() };
    assert_eq!(editor.sync(&files, &directory, &mut record, &mut held).await, Ok(true));
    assert_eq!(fs::read(&original).unwrap(), b"changed on the far side");
    // Replace, which works.
    settle(&files, &directory, &mut record, &mut held.deferred, conflict, Some(1)).await.unwrap();
    assert_eq!(fs::read(&original).unwrap(), b"changed here");
    session.close_in_place();
}

#[tokio::test]
async fn a_record_whose_copy_is_gone_is_let_go() {
    let root = TestDirectory::new();
    let Some((session, files)) = local_files().await else { return };
    let Opened { original, directory, local, mut record } = opened(&root.0, &files).await;
    let editor = editor(&root.0);
    let mut held = Held::default();

    // An editor that removes the file and writes it again is not gone.
    fs::remove_file(&local).unwrap();
    assert_eq!(editor.sync(&files, &directory, &mut record, &mut held).await, Ok(false));
    assert!(directory.join(RECORD).is_file());
    fs::write(&local, b"saved by writing a new file").unwrap();
    assert_eq!(editor.sync(&files, &directory, &mut record, &mut held).await, Ok(true));
    assert_eq!(fs::read(&original).unwrap(), b"saved by writing a new file");

    // Gone at two looks: the record goes, and what else is there stays.
    fs::remove_file(&local).unwrap();
    fs::write(directory.join("kept by the editor"), b"").unwrap();
    assert_eq!(editor.sync(&files, &directory, &mut record, &mut held).await, Ok(false));
    assert_eq!(editor.sync(&files, &directory, &mut record, &mut held).await, Ok(false));
    assert!(!directory.join(RECORD).exists());
    assert!(directory.join("kept by the editor").is_file());
    assert!(editor.records().is_empty());
    session.close_in_place();
}

#[tokio::test]
async fn a_copy_whose_file_was_removed_goes_once_its_editor_quits() {
    let root = TestDirectory::new();
    let Some((session, files)) = local_files().await else { return };
    let Opened { original, directory, local, mut record } = opened(&root.0, &files).await;
    record.editor = Some(EditorApplication { bundle: "app.editor".into(), seen: true });
    fs::remove_file(&original).unwrap();

    // An edit not sent is the only copy of it.
    fs::write(&local, b"an edit not yet sent").unwrap();
    cleanup(&files, &directory, &mut record, &[]).await.unwrap();
    assert_eq!(fs::read(&local).unwrap(), b"an edit not yet sent");
    // Its editor is still running.
    record.local = LocalVersion::read(&local).unwrap();
    cleanup(&files, &directory, &mut record, &["app.editor".into()]).await.unwrap();
    assert!(local.is_file());

    cleanup(&files, &directory, &mut record, &[]).await.unwrap();
    assert!(!directory.exists());
    session.close_in_place();
}

#[tokio::test]
async fn editor_saves_use_sftp_versions_and_a_conflict_can_be_saved_beside_the_original() {
    let root = TestDirectory::new();
    let original = root.0.join("remote.txt");
    let local = root.0.join("document.txt");
    fs::write(&original, b"original").unwrap();
    let Some((session, files)) = local_files().await else { return };
    let path = original.to_str().unwrap().to_owned();
    let remote = version(&files, &path).await.unwrap().unwrap();
    download(&files, &path, &local, remote).await.unwrap();
    let mut record =
        Record { path, local: LocalVersion::read(&local).unwrap(), remote, ..Record::blank() };
    fs::write(&local, b"edited by the user").unwrap();
    // An imported draft always asks, even if the original server version
    // is still there and the user has not opened the migrated copy yet.
    record.legacy = true;
    let editor = editor(&root.0);
    let mut held = Held::default();
    // Nobody could be asked: nothing is done, and nothing is put off.
    assert!(editor.sync(&files, &root.0, &mut record, &mut held).await.is_err());
    assert!(held.deferred.is_empty());
    assert_eq!(fs::read(&local).unwrap(), b"edited by the user");
    assert_eq!(fs::read(&original).unwrap(), b"original");
    publish(&files, &root.0, &mut record, LocalVersion::read(&local).unwrap(), remote)
        .await
        .unwrap();
    assert!(!record.legacy);
    assert_eq!(fs::read(&original).unwrap(), b"edited by the user");

    fs::write(&original, b"independent server revision").unwrap();
    fs::write(&local, b"second local edit").unwrap();
    let expected = record.remote;
    let stamp = LocalVersion::read(&local).unwrap();
    assert!(publish(&files, &root.0, &mut record, stamp, expected).await.is_err());
    assert_eq!(fs::read(&original).unwrap(), b"independent server revision");
    save_copy(&files, &root.0, &mut record, stamp).await.unwrap();
    assert_eq!(fs::read(&record.path).unwrap(), b"second local edit");
    let recovered: Record =
        serde_json::from_slice(&fs::read(root.0.join(RECORD)).unwrap()).unwrap();
    assert_eq!(recovered.path, record.path);
    assert_eq!(recovered.local, stamp);
    session.close_in_place();
}
