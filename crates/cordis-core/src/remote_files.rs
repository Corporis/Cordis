//! Files where a session's shell is running.
//!
//! One adapter: SFTP is spoken over a lease's [`Channel`], which is a
//! subsystem channel on a remote session, `ssh -s` through an OpenSSH
//! master, and this machine's `sftp-server` on a local one. The protocol
//! above it is `cordis-files`, written once over any byte stream; its types
//! are the ones a consumer sees, and `russh-sftp`'s stop inside it (§8).

use std::path::Path;
use std::time::Duration;

use cordis_files::{Entry, Error, Files, Result};
use tokio_util::sync::CancellationToken;

use crate::connection::{Channel, Connection};
use crate::error::CordisError;

/// How long the server is given to start and agree on a version.
const START_TIMEOUT: Duration = Duration::from_secs(15);

struct Sftp(Channel);

#[async_trait::async_trait]
impl cordis_files::Transport for Sftp {
    async fn read(&mut self) -> Result<Option<Vec<u8>>> {
        self.0.read().await.map_err(|error| Error::Disconnected { cause: error.cause })
    }
    async fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.0.write(bytes).await.map_err(|error| Error::Disconnected { cause: error.cause })
    }
    async fn close(&mut self) {
        self.0.close().await;
    }
}

impl Connection {
    /// Starts a file session where this lease's shell is running.
    ///
    /// A session of its own, beside the shell: a listing never waits behind
    /// what the terminal is doing, and closing the files closes nothing else.
    pub async fn files(&self) -> std::result::Result<RemoteFiles, CordisError> {
        let start = async {
            let channel = self.sftp().await?;
            Files::start(Sftp(channel))
                .await
                .map_err(|error| CordisError::Protocol { cause: error.to_string() })
        };
        let files = tokio::time::timeout(START_TIMEOUT, start)
            .await
            .map_err(|_| CordisError::TimedOut { millis: START_TIMEOUT.as_millis() as u64 })??;
        let local = matches!(self, Connection::Local(_));
        Ok(RemoteFiles { inner: files, local, _connection: self.clone() })
    }
}

/// Files on the machine a session's shell is running on.
///
/// Holds the lease it was opened on, so the connection outlives the shell
/// that granted it for as long as a browser is open.
pub struct RemoteFiles {
    inner: Files,
    local: bool,
    _connection: Connection,
}

impl RemoteFiles {
    /// Whether these files are on this machine, so a path is also a local
    /// path: a preview can show the file itself instead of a copy.
    pub fn is_local(&self) -> bool {
        self.local
    }

    /// The account's home directory, as an absolute path.
    pub async fn home(&self) -> Result<String> {
        self.inner.home().await
    }

    /// `path` with `.`, `..` and links resolved, as the server sees it.
    pub async fn resolve(&self, path: &str) -> Result<String> {
        self.inner.resolve(path).await
    }

    /// What is in `directory`, sorted by name, links listed as links.
    pub async fn list(
        &self,
        directory: &str,
        cancellation: &CancellationToken,
    ) -> Result<Vec<Entry>> {
        until_cancelled(cancellation, self.inner.list(directory)).await
    }

    /// What `path` is, looking through a link.
    pub async fn stat(&self, path: &str) -> Result<Entry> {
        self.inner.stat(path).await
    }

    /// What `path` is, reporting a link as a link.
    pub async fn lstat(&self, path: &str) -> Result<Entry> {
        self.inner.lstat(path).await
    }

    /// Copies `path` to `destination` on this machine, returning the bytes
    /// copied. `destination` is replaced if it exists, and appears only once
    /// the copy is whole. `progress` hears the running total after each chunk.
    pub async fn download(
        &self,
        path: &str,
        destination: &str,
        progress: impl Fn(u64) + Send,
        cancellation: &CancellationToken,
    ) -> Result<u64> {
        let destination = local_path(destination)?;
        self.inner.download(path, destination, cancellation, progress).await
    }

    /// Copies `source` on this machine to `path`, returning the bytes
    /// copied. Refuses to replace an existing file unless `replace` is set,
    /// and never replaces a directory.
    pub async fn upload(
        &self,
        source: &str,
        path: &str,
        replace: bool,
        progress: impl Fn(u64) + Send,
        cancellation: &CancellationToken,
    ) -> Result<u64> {
        let source = local_path(source)?;
        self.inner.upload(source, path, replace, cancellation, progress).await
    }

    /// Puts `source` here in place of `path`, only while `path` is still
    /// `expected_size` bytes last modified at `expected_modified`; otherwise
    /// `Changed`. Keeps the file's permissions and writes through a link.
    /// Returns what `path` is afterwards.
    pub async fn write_back(
        &self,
        source: &str,
        path: &str,
        expected_size: u64,
        expected_modified: Option<u64>,
        progress: impl Fn(u64) + Send,
        cancellation: &CancellationToken,
    ) -> Result<Entry> {
        let source = local_path(source)?;
        self.inner
            .write_back(source, path, expected_size, expected_modified, cancellation, progress)
            .await
    }

    pub async fn make_directory(&self, path: &str) -> Result<()> {
        self.inner.make_directory(path).await
    }

    /// Makes one directory closed to other accounts, or closes the one
    /// already there; never through a link.
    pub async fn make_private_directory(&self, path: &str) -> Result<()> {
        self.inner.make_private_directory(path).await
    }

    /// Moves `from` to `to`, replacing a file at `to` only when asked.
    pub async fn rename(&self, from: &str, to: &str, replace: bool) -> Result<()> {
        self.inner.rename(from, to, replace).await
    }

    /// Removes a file, a link, or an empty directory.
    pub async fn remove(&self, path: &str) -> Result<()> {
        self.inner.remove(path).await
    }

    /// Removes `path` and everything under it without following links,
    /// returning how many things were removed. Cancelling stops the walk;
    /// what was removed stays removed.
    pub async fn remove_tree(&self, path: &str, cancellation: &CancellationToken) -> Result<u64> {
        until_cancelled(cancellation, self.inner.remove_tree(path)).await
    }

    /// How many things [`Self::remove_tree`] would remove at `path`, the
    /// directory itself included, walked without following links.
    pub async fn count_tree(&self, path: &str, cancellation: &CancellationToken) -> Result<u64> {
        until_cancelled(cancellation, self.inner.count_tree(path)).await
    }

    /// [`Self::remove_tree`], telling `removed` the running count after each
    /// thing goes.
    pub async fn remove_tree_reporting(
        &self,
        path: &str,
        cancellation: &CancellationToken,
        removed: &(dyn Fn(u64) + Send + Sync),
    ) -> Result<u64> {
        until_cancelled(cancellation, self.inner.remove_tree_reporting(path, removed)).await
    }

    /// Ends the file session. The shell is untouched.
    pub async fn close(&self) {
        self.inner.close().await;
    }
}

/// `work`, unless `cancellation` is raised first.
async fn until_cancelled<T>(
    cancellation: &CancellationToken,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::select! {
        biased;
        _ = cancellation.cancelled() => Err(Error::Cancelled),
        result = work => result,
    }
}

/// A path on this machine, which must be absolute: a relative one would be
/// resolved against whatever directory the process happens to be in.
fn local_path(path: &str) -> Result<&Path> {
    let local = Path::new(path);
    if local.is_absolute() {
        Ok(local)
    } else {
        Err(Error::Failed { cause: format!("{path} is not an absolute path") })
    }
}
