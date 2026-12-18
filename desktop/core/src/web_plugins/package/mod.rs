//! Install, update, discover and remove a web package.
//!
//! A package is a directory of HTML, CSS and JavaScript. Native libraries,
//! install scripts, symlinks and executable bits are refused. Nothing here
//! runs the page.

mod bundled;
mod cli;
mod discover;
mod github;
mod lifecycle;
mod validate;
mod zip;

pub use bundled::{align_bundled, is_bundled};
pub use cli::from_command_line;
pub(crate) use discover::{InstalledCopy, installed_copy};
pub use discover::{directory, ids_on_disk, load, reopen};
pub use github::install_latest_release;
pub use lifecycle::{install, uninstall, update};
pub(crate) use validate::MAX_FILE;

#[cfg(test)]
pub(crate) use super::fixtures::{sample_manifest, scratch, write_package};

/// What an update moves the old package to while the new one is published.
const BACKUP: &str = ".update-backup-";

/// The readers of what a release download brings, for `fuzz/` (spec §18).
/// Nothing here touches the disk or the network. Not an API.
#[doc(hidden)]
pub mod fuzzing {
    pub use super::github::release_tag;
    pub use super::zip::LIMIT as ZIP_LIMIT;

    /// One archive entry: its path parts, and its bytes (`None` for a folder).
    pub type Entry = (Vec<String>, Option<Vec<u8>>);

    /// A release archive as installing reads it.
    pub fn zip(bytes: &[u8]) -> Result<Vec<Entry>, &'static str> {
        let items = super::zip::read(bytes)?;
        Ok(items.into_iter().map(|item| (item.parts, item.content)).collect())
    }

    /// Where curl's report of an archive request leads, when it is followed.
    pub fn redirect(written: &[u8]) -> Option<String> {
        let (status, next) = super::github::written(written).ok()?;
        super::github::follows(status, &next).then_some(next)
    }
}
