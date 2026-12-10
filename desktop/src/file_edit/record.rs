//! What a copy's folder keeps about it: the stamps of both sides, what it
//! held when they last matched, and the files that hold them.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use cordis_core::files::Entry as FileEntry;
use cordis_desktop_core::library::hex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{RECORD, SET_ASIDE};
use crate::platform::open_no_follow;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct LocalVersion {
    pub(super) size: u64,
    pub(super) inode: u64,
    pub(super) modified: i64,
    pub(super) nanos: i64,
}

impl LocalVersion {
    pub(super) fn of(file: &File) -> io::Result<Self> {
        #[cfg(windows)]
        {
            let (size, inode, modified) = crate::platform::file_stamp(file)?;
            Ok(Self { size, inode, modified, nanos: 0 })
        }
        #[cfg(unix)]
        Self::from_metadata(&file.metadata()?)
    }

    #[cfg(unix)]
    fn from_metadata(metadata: &fs::Metadata) -> io::Result<Self> {
        if !metadata.is_file() {
            return Err(io::Error::other("The editing copy is no longer a regular file."));
        }
        Ok(Self {
            size: metadata.len(),
            inode: metadata.ino(),
            modified: metadata.mtime(),
            // Not the change time: opening the copy moves it, and that is no save.
            nanos: metadata.mtime_nsec(),
        })
    }

    pub(super) fn read(path: &Path) -> io::Result<Self> {
        #[cfg(windows)]
        return Self::of(&read_no_follow(path)?);
        #[cfg(unix)]
        Self::from_metadata(&fs::symlink_metadata(path)?)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct RemoteVersion {
    pub(super) size: u64,
    pub(super) modified: Option<u64>,
}

impl From<&FileEntry> for RemoteVersion {
    fn from(entry: &FileEntry) -> Self {
        Self { size: entry.size, modified: entry.modified }
    }
}

/// What a copy holds: its length and a SHA-256 of its bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Content {
    pub(super) size: u64,
    pub(super) hash: String,
}

impl Content {
    pub(super) fn read(path: &Path) -> io::Result<Self> {
        Self::of(&mut File::open(path)?)
    }

    /// From the start, through `reader`, to its end.
    pub(super) fn of(reader: &mut impl Read) -> io::Result<Self> {
        let mut hashing = Hashing::new(io::sink());
        io::copy(reader, &mut hashing)?;
        Ok(hashing.content())
    }
}

/// Writes through to `inner`, keeping count and a hash of what went.
pub(super) struct Hashing<W> {
    pub(super) inner: W,
    hasher: Sha256,
    pub(super) size: u64,
}

impl<W: Write> Hashing<W> {
    pub(super) fn new(inner: W) -> Self {
        Self { inner, hasher: Sha256::new(), size: 0 }
    }

    pub(super) fn content(&self) -> Content {
        Content { size: self.size, hash: hex(&self.hasher.clone().finalize()) }
    }
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes)?;
        self.hasher.update(&bytes[..written]);
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// The bytes a pull wrote over, kept beside the copy in its own folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Aside {
    /// The pull was clean. They go at the next sync that finds it so.
    Pending,
    /// Something else wrote into the copy as the pull did: they may be the
    /// only copy of an edit, and are offered until the person decides.
    Offered,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Record {
    pub(super) path: String,
    pub(super) name: String,
    pub(super) local: LocalVersion,
    pub(super) remote: RemoteVersion,
    #[serde(default)]
    pub(super) editor: Option<EditorApplication>,
    #[serde(default)]
    pub(super) opened: Option<Uuid>,
    /// The SHA-256 of the copy when it last matched the far side, so an edit
    /// that leaves the stamp as it was still shows. A record from before has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) hash: Option<String>,
    /// The copy holds an edit its stamp does not show: one the hash caught.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) edited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) aside: Option<Aside>,
}

pub(super) fn file_name(name: &str) -> bool {
    matches!(Path::new(name).components().next(), Some(Component::Normal(part)) if part == name)
        && name != RECORD
        && name != SET_ASIDE
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct EditorApplication {
    pub(super) bundle: String,
    pub(super) seen: bool,
}

impl Record {
    /// A copy of the far side's `path`, named `name`, that no editor has
    /// opened yet and that holds nothing unsent.
    pub(super) fn new(
        path: String,
        name: String,
        local: LocalVersion,
        remote: RemoteVersion,
        hash: Option<String>,
    ) -> Self {
        Self {
            path,
            name,
            local,
            remote,
            editor: None,
            opened: None,
            hash,
            edited: false,
            aside: None,
        }
    }

    #[cfg(test)]
    pub(super) fn blank() -> Self {
        Self::new(
            "/remote/document.txt".into(),
            "document.txt".into(),
            LocalVersion { size: 0, inode: 0, modified: 0, nanos: 0 },
            RemoteVersion { size: 0, modified: Some(0) },
            None,
        )
    }

    pub(super) fn copy(&self, directory: &Path) -> PathBuf {
        directory.join(&self.name)
    }

    /// The copy, as `stamp`, holds something the far side has not been sent.
    pub(super) fn unsent(&self, stamp: LocalVersion) -> bool {
        self.edited || self.aside == Some(Aside::Offered) || stamp != self.local
    }

    /// What the copy held at the last sync, when the record knows.
    pub(super) fn content(&self) -> Option<Content> {
        self.hash.clone().map(|hash| Content { size: self.local.size, hash })
    }

    /// The far side's file is no longer the one the copy last matched,
    /// though its size and time are: a version no stat can equal, so the
    /// next step pulls it, or asks when the copy holds an edit.
    pub(super) fn far_side_replaced(&mut self) {
        self.remote.modified = None;
    }

    /// The copy and the far side's file are in step at `local`, holding `hash`.
    pub(super) fn synced(
        &mut self,
        local: LocalVersion,
        remote: RemoteVersion,
        hash: Option<String>,
    ) {
        self.local = local;
        self.remote = remote;
        self.hash = hash;
        self.edited = false;
    }

    pub(super) fn save(&self, directory: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        cordis_desktop_core::storage::write_atomically(&directory.join(RECORD), &bytes)
    }
}

pub(super) struct Temporary(pub(super) PathBuf);

impl Temporary {
    pub(super) fn new(directory: &Path) -> Self {
        Self(directory.join(format!(".transfer-{}", Uuid::new_v4())))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// `path` to be read, refused when it is a symbolic link.
pub(super) fn read_no_follow(path: &Path) -> io::Result<File> {
    open_no_follow(OpenOptions::new().read(true), path)
}

/// A new file at `path` only this account can read, refused when anything
/// is there already.
pub(super) fn create_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(path)
}

/// `path` and any folder above it that is missing, closed to other accounts.
pub(super) fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(path)
}
