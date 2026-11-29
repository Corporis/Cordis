//! What crosses the file connection: asking for the far side's version,
//! bringing its file into a copy, and sending a copy back.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use tether_core::files::{Error as FileError, Kind as FileKind};
use tether_core::{CancellationToken, RemoteFiles};

use super::install::{Installed, install};
use super::record::{
    Aside, Content, Hashing, LocalVersion, Record, RemoteVersion, Temporary, create_private,
    read_no_follow,
};
use super::roots::remove_copy;
use super::{SET_ASIDE, describe};

pub(super) async fn cleanup(
    files: &RemoteFiles,
    directory: &Path,
    record: &mut Record,
    applications: &[String],
) -> Result<(), String> {
    let Some(editor) = &mut record.editor else { return Ok(()) };
    if applications.contains(&editor.bundle) {
        if !editor.seen {
            editor.seen = true;
            record.save(directory).map_err(describe)?;
        }
    } else if editor.seen
        && !record.legacy
        // A file removed on the far side leaves nothing to keep in step with.
        && version(files, &record.path).await?.is_none_or(|current| current == record.remote)
        && !record.unsent(LocalVersion::read(&record.copy(directory)).map_err(describe)?)
    {
        remove_copy(directory, record)?;
    }
    Ok(())
}

pub(super) async fn version(
    files: &RemoteFiles,
    path: &str,
) -> Result<Option<RemoteVersion>, String> {
    match files.stat(path).await {
        Ok(entry) if entry.kind == FileKind::File && entry.modified.is_some() => {
            Ok(Some(RemoteVersion::from(&entry)))
        }
        Ok(entry) if entry.kind == FileKind::File => {
            Err("The server did not report a modification time.".into())
        }
        Ok(_) => Err("The server path no longer names a regular file.".into()),
        Err(FileError::NotFound { .. }) => Ok(None),
        Err(error) => Err(describe(error)),
    }
}

/// Whether the far side's file, as `current`, still holds what the copy
/// held when they last matched. A replacement can keep the size and the
/// time (`cp -p`, `rsync -t`, a write in the same second), so the bytes are
/// compared. A record that knows no hash has nothing to compare: it differs.
pub(super) async fn holds_synced(
    files: &RemoteFiles,
    directory: &Path,
    record: &Record,
    current: RemoteVersion,
) -> Result<bool, String> {
    let Some(hash) = &record.hash else { return Ok(false) };
    if current != record.remote {
        return Ok(false);
    }
    let temporary = Temporary::new(directory);
    download(files, &record.path, &temporary.0, current).await?;
    Ok(&Content::read(&temporary.0).map_err(describe)?.hash == hash)
}

pub(super) async fn download(
    files: &RemoteFiles,
    path: &str,
    local: &Path,
    expected: RemoteVersion,
) -> Result<(), String> {
    files
        .download(path, &local.to_string_lossy(), |_| {}, &CancellationToken::new())
        .await
        .map_err(describe)?;
    fs::set_permissions(local, fs::Permissions::from_mode(0o600)).map_err(describe)?;
    if version(files, path).await? != Some(expected)
        || LocalVersion::read(local).map_err(describe)?.size != expected.size
    {
        return Err("The server file changed during download.".into());
    }
    Ok(())
}

/// Brings the far side's file, as `current`, into the copy: only while the
/// copy is still `stamp` and, when `expected` is given, still holds it.
/// `false` when it holds an edit its stamp did not show: the record says so
/// from now on, and the caller asks.
pub(super) async fn pull(
    files: &RemoteFiles,
    directory: &Path,
    record: &mut Record,
    stamp: LocalVersion,
    current: RemoteVersion,
    expected: Option<Content>,
) -> Result<bool, String> {
    if record.aside == Some(Aside::Offered) {
        return Err("Bytes set aside from this copy are still to be decided on.".into());
    }
    let temporary = Temporary::new(directory);
    download(files, &record.path, &temporary.0, current).await?;
    // Any bytes still set aside are a clean pull's, or ones a failed pull
    // left: either way, what the copy holds now is what this one keeps.
    let aside = directory.join(SET_ASIDE);
    match fs::remove_file(&aside) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(describe(error)),
        _ => {}
    }
    let local = record.copy(directory);
    let installed = tokio::task::spawn_blocking(move || {
        install(&temporary.0, &local, stamp, expected.as_ref(), &aside)
    })
    .await
    .map_err(describe)??;
    match installed {
        Installed::Moved => return Ok(true),
        Installed::Edited => record.edited = true,
        Installed::Clean { stamp, content } => {
            record.synced(stamp, current, Some(content.hash));
            record.aside = Some(Aside::Pending);
        }
        Installed::Overwritten { clean } => {
            if let Some((stamp, content)) = clean {
                record.synced(stamp, current, Some(content.hash));
            }
            record.aside = Some(Aside::Offered);
        }
    }
    record.save(directory).map_err(describe)?;
    Ok(!record.edited)
}

async fn snapshot(
    directory: &Path,
    local: PathBuf,
    stamp: LocalVersion,
) -> Result<Option<(Temporary, Content)>, String> {
    let temporary = Temporary::new(directory);
    tokio::task::spawn_blocking(move || {
        let mut source = read_no_follow(&local)?;
        if LocalVersion::of(&source.metadata()?)? != stamp {
            return Ok(None);
        }
        let mut target = Hashing::new(create_private(&temporary.0)?);
        io::copy(&mut source, &mut target)?;
        if LocalVersion::read(&local)? != stamp {
            return Ok(None);
        }
        let content = target.content();
        Ok::<_, io::Error>(Some((temporary, content)))
    })
    .await
    .map_err(describe)?
    .map_err(describe)
}

pub(super) async fn publish(
    files: &RemoteFiles,
    directory: &Path,
    record: &mut Record,
    stamp: LocalVersion,
    expected: RemoteVersion,
) -> Result<(), String> {
    let Some((source, content)) = snapshot(directory, record.copy(directory), stamp).await? else {
        return Ok(());
    };
    let written = files
        .write_back(
            &source.0.to_string_lossy(),
            &record.path,
            expected.size,
            expected.modified,
            |_| {},
            &CancellationToken::new(),
        )
        .await
        .map_err(describe)?;
    record.synced(stamp, RemoteVersion::from(&written), Some(content.hash));
    record.save(directory).map_err(describe)
}

/// Keeps the copy beside its file on the far side under a name of its own,
/// and edits that from now on: the editor's next save goes there rather
/// than over the other change.
pub(super) async fn save_copy(
    files: &RemoteFiles,
    directory: &Path,
    record: &mut Record,
    stamp: LocalVersion,
) -> Result<(), String> {
    let Some((source, content)) = snapshot(directory, record.copy(directory), stamp).await? else {
        return Ok(());
    };
    let (path, remote) = upload_beside(files, &source.0, &record.path).await?;
    record.path = path;
    record.synced(stamp, remote, Some(content.hash));
    record.save(directory).map_err(describe)
}

/// `source` uploaded beside the far side's `path`, as “name edited” or the
/// first such name not taken. Nothing there is replaced.
pub(super) async fn upload_beside(
    files: &RemoteFiles,
    source: &Path,
    path: &str,
) -> Result<(String, RemoteVersion), String> {
    let (parent, original) = path.rsplit_once('/').ok_or("Invalid server path.")?;
    let (stem, suffix) = original
        .rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map_or((original, String::new()), |(stem, ext)| (stem, format!(".{ext}")));
    for number in 1..=1000 {
        let marker = if number == 1 { " edited".into() } else { format!(" edited {number}") };
        let path = format!("{parent}/{stem}{marker}{suffix}");
        match files
            .upload(&source.to_string_lossy(), &path, false, |_| {}, &CancellationToken::new())
            .await
        {
            Ok(_) => {
                let remote =
                    version(files, &path).await?.ok_or("The new server file disappeared.")?;
                return Ok((path, remote));
            }
            Err(FileError::Exists { .. }) => continue,
            Err(error) => return Err(describe(error)),
        }
    }
    Err("No unused name for the editing copy.".into())
}
