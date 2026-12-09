//! Cordis's cache, in the same place on every machine: `~/.cache/cordis`,
//! with `previews` (copies fetched to be looked at, here) and `pasted`
//! (files pasted into a terminal, on whichever machine its shell runs).
//!
//! Each preview and each paste is a folder of its own, closed to other
//! accounts and named by when it was made. Nothing is checked as it is
//! written: a sweep, soon after launch and every few hours after, takes
//! every folder older than [`KEEP`] here and on each machine a terminal is
//! connected to. Edit copies hold work and are not here (`file_edit`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Local, NaiveDateTime, TimeDelta, TimeZone};
use cordis_core::files::{Error as FileError, Kind};
use cordis_core::{CancellationToken, RemoteFiles};

pub(crate) const PREVIEWS: &str = "previews";
pub(crate) const PASTED: &str = "pasted";
const KINDS: [&str; 2] = [PREVIEWS, PASTED];

/// How long a preview or a paste is kept.
const KEEP: TimeDelta = TimeDelta::days(7);
/// How long after launch the first sweep runs: terminals have connected.
pub(crate) const FIRST_SWEEP: Duration = Duration::from_secs(60);
/// How often the sweep runs after that.
pub(crate) const SWEEP_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// A folder's name starts with when it was made, to the millisecond.
const STAMP: &str = "%Y%m%d-%H%M%S-%3f";
const STAMP_LENGTH: usize = "20261126-130509-123".len();

/// `kind` in the cache under `home`, as a far side writes its paths.
pub(crate) fn remote(home: &str, kind: &str) -> String {
    format!("{}/.cache/cordis/{kind}", home.trim_end_matches('/'))
}

/// The cache here, made or not: what Settings ▸ Files shows.
pub(crate) fn location() -> io::Result<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| io::Error::other("This account has no home."))?;
    Ok(home.join(".cache").join("cordis"))
}

/// `kind` here, made if missing; `cordis` and what is in it closed to
/// other accounts. `~/.cache` itself is left as it is.
pub(crate) fn here(kind: &str) -> io::Result<PathBuf> {
    let root = location()?;
    if let Some(cache) = root.parent() {
        fs::create_dir_all(cache)?;
    }
    private_directory(&root, &[kind])
}

/// A new folder of `kind` here, named for now: its name, for the same
/// folder on a far side, and its path.
pub(crate) fn folder(kind: &str) -> io::Result<(String, PathBuf)> {
    let name = folder_name();
    let path = private_directory(&here(kind)?, &[&name])?;
    Ok((name, path))
}

/// A new folder's name, for one made only on a far side.
pub(crate) fn folder_name() -> String {
    name_for(Local::now(), &uuid::Uuid::new_v4().simple().to_string()[..8])
}

fn name_for(at: DateTime<Local>, word: &str) -> String {
    format!("{}-{word}", at.format(STAMP))
}

/// When a folder named `name` was made; `None` for a name not made here,
/// which no sweep touches.
fn made(name: &str) -> Option<DateTime<Local>> {
    let stamp = name.get(..STAMP_LENGTH)?;
    let naive = NaiveDateTime::parse_from_str(stamp, STAMP).ok()?;
    Local.from_local_datetime(&naive).earliest()
}

fn expired(name: &str, now: DateTime<Local>) -> bool {
    made(name).is_some_and(|made| now - made > KEEP)
}

/// What the cache here takes on disk. Walks it: not for the window's thread.
pub(crate) fn bytes() -> u64 {
    location().map_or(0, |root| crate::files_shelf::directory_bytes(&root))
}

/// Every preview and paste here, gone: Clear in Settings ▸ Files.
pub(crate) fn clear() {
    if let Ok(root) = location() {
        clear_root(&root);
    }
}

fn clear_root(root: &Path) {
    for kind in KINDS {
        for entry in fs::read_dir(root.join(kind)).into_iter().flatten().flatten() {
            remove(&entry.path());
        }
    }
}

/// Takes the expired folders here. Not for the window's thread.
pub(crate) fn sweep_here(now: DateTime<Local>) {
    let Ok(root) = location() else { return };
    sweep_root(&root, now);
}

fn sweep_root(root: &Path, now: DateTime<Local>) {
    for kind in KINDS {
        for entry in fs::read_dir(root.join(kind)).into_iter().flatten().flatten() {
            if expired(&entry.file_name().to_string_lossy(), now) {
                remove(&entry.path());
            }
        }
    }
}

/// Takes the expired pastes on a far side. A far side nothing was ever
/// pasted to has no folder, which is not a failure.
pub(crate) async fn sweep_there(files: &RemoteFiles, now: DateTime<Local>) {
    let Ok(home) = files.home().await else { return };
    let listed = files.list(&remote(&home, PASTED), &CancellationToken::new()).await;
    for entry in listed.into_iter().flatten() {
        if entry.kind == Kind::Directory && expired(&entry.name, now) {
            let _ = files.remove_tree(&entry.path, &CancellationToken::new()).await;
        }
    }
}

/// Sends `sources` from here into a new paste folder named `name` on the
/// far side; the paths there they arrived at. `sent` hears the bytes sent
/// so far, all the files together.
pub(crate) async fn send_pasted(
    files: &RemoteFiles,
    name: &str,
    sources: &[PathBuf],
    sent: impl Fn(u64) + Send + Sync + Clone + 'static,
) -> Result<Vec<String>, FileError> {
    let home = files.home().await?;
    let home = home.trim_end_matches('/');
    match files.make_directory(&format!("{home}/.cache")).await {
        Ok(()) | Err(FileError::Exists { .. }) => {}
        Err(error) => return Err(error),
    }
    let cordis = format!("{home}/.cache/cordis");
    let folder = format!("{}/{name}", remote(home, PASTED));
    for directory in [cordis.as_str(), &remote(home, PASTED), &folder] {
        files.make_private_directory(directory).await?;
    }
    let mut arrived = Vec::new();
    let mut before = 0;
    for source in sources {
        let file = source.file_name().map_or_else(
            || cordis_plugin::text::FALLBACK_FILE_NAME.to_owned(),
            |name| cordis_plugin::text::file_name(&name.to_string_lossy()),
        );
        let target = format!("{folder}/{file}");
        let source = source.display().to_string();
        let report = sent.clone();
        let moved = files
            .upload(
                &source,
                &target,
                false,
                move |bytes| report(before + bytes),
                &CancellationToken::new(),
            )
            .await?;
        before += moved;
        sent(before);
        arrived.push(target);
    }
    Ok(arrived)
}

fn remove(path: &Path) {
    let _ = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        _ => fs::remove_file(path),
    };
}

/// `root` and each of `parts` under it, made if missing and closed to others.
fn private_directory(root: &Path, parts: &[&str]) -> io::Result<PathBuf> {
    let mut directory = root.to_owned();
    for part in std::iter::once(None).chain(parts.iter().map(Some)) {
        if let Some(part) = part {
            directory.push(part);
        }
        match fs::create_dir(&directory) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        // Not through a link someone else could have left under this name.
        if !fs::symlink_metadata(&directory)?.is_dir() {
            return Err(io::Error::other("The cache directory is not a directory."));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(directory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn scratch() -> PathBuf {
        let path = std::env::temp_dir().join(format!("cordis-cache-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        path
    }

    fn at(day: u32, hour: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 11, day, hour, 0, 0).unwrap()
    }

    #[test]
    fn both_sides_keep_it_in_one_place() {
        assert_eq!(remote("/home/a", PASTED), "/home/a/.cache/cordis/pasted");
        assert_eq!(remote("/home/a/", PREVIEWS), "/home/a/.cache/cordis/previews");
        assert!(location().unwrap().ends_with(".cache/cordis"));
    }

    #[test]
    fn a_folder_is_named_by_when_and_kept_a_week() {
        let name = name_for(at(1, 13), "ab12cd34");
        assert_eq!(name, "20261101-130000-000-ab12cd34");
        assert_eq!(made(&name), Some(at(1, 13)));
        assert!(!expired(&name, at(8, 12)));
        assert!(expired(&name, at(8, 14)));
        // A name not made here is never taken.
        assert!(!expired("notes", at(30, 0)));
        assert!(!expired("2026-not-a-stamp-at-all", at(30, 0)));
    }

    #[cfg(unix)]
    #[test]
    fn a_sweep_takes_only_what_expired_and_only_what_is_ours() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch().join("cordis");
        let old = private_directory(&root, &[PASTED, &name_for(at(1, 0), "old")]).unwrap();
        let new = private_directory(&root, &[PREVIEWS, &name_for(at(9, 0), "new")]).unwrap();
        let theirs = private_directory(&root, &[PASTED, "theirs"]).unwrap();
        fs::write(old.join("image.png"), b"x").unwrap();
        for made in [&root, &root.join(PASTED), &old] {
            assert_eq!(fs::metadata(made).unwrap().permissions().mode() & 0o777, 0o700);
        }
        // One already there and open to others is closed.
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).unwrap();
        private_directory(&root, &[PREVIEWS, &name_for(at(9, 0), "new")]).unwrap();
        assert_eq!(fs::metadata(&new).unwrap().permissions().mode() & 0o777, 0o700);
        sweep_root(&root, at(10, 0));
        assert!(!old.exists());
        assert!(new.exists() && theirs.exists());
        fs::remove_dir_all(root.parent().unwrap()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn clearing_takes_every_preview_and_paste_and_nothing_beside_or_behind_them() {
        let (root, outside) = (scratch().join("cordis"), scratch());
        let preview = private_directory(&root, &[PREVIEWS, "any"]).unwrap();
        fs::write(preview.join("copy"), b"x").unwrap();
        let pasted = private_directory(&root, &[PASTED]).unwrap();
        fs::write(outside.join("kept"), b"x").unwrap();
        std::os::unix::fs::symlink(&outside, pasted.join("link")).unwrap();
        let beside = private_directory(&root, &["other"]).unwrap();
        fs::write(beside.join("kept"), b"x").unwrap();
        clear_root(&root);
        assert_eq!(fs::read_dir(root.join(PREVIEWS)).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&pasted).unwrap().count(), 0);
        assert!(outside.join("kept").exists() && beside.join("kept").exists());
        fs::remove_dir_all(root.parent().unwrap()).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }
}
