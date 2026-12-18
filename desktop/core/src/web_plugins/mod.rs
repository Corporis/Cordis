//! Web plugins installed after shipment.
//!
//! A package is a manifest plus HTML, CSS and JavaScript. The host copies
//! it under application support, registers it after the built-in plugins,
//! and opens panel pages when shown. Status contributions also keep a hidden
//! page alive while enabled, independently of terminal tabs. The page calls
//! `cordis.call`. It does not load native code. The script runner is the
//! `web` feature; without it a package still installs and its page stays
//! idle. The Mac and Windows apps show the page in the inspector. The files that
//! page may read are decided here, before any web view is opened.

mod contract;
#[cfg(test)]
mod fixtures;
mod gateway;
mod manifest;
#[cfg(any(target_os = "macos", windows))]
mod network;
mod package;
mod panel;
mod plugin;
mod serve;

pub use contract::{AttachedPage, Declared, Package, PageCall, WebPage};
pub use manifest::custom_url as settings_url;
pub use serve::{
    MAX_IPC, PAGE_CONTEXT, PAGE_SHOWN, bridge_script, dispatch, event_script, navigation_allowed,
    page_url, read_asset, unavailable,
};

/// The headless runner, for builds without a native web view.
#[cfg(not(any(target_os = "macos", windows)))]
mod page;

#[doc(hidden)]
pub use package::fuzzing;
pub use package::{
    align_bundled, directory, from_command_line, ids_on_disk, install, install_latest_release,
    is_bundled, load, reopen, uninstall, update,
};

use crate::plugins::Registry;

/// The Install button on Settings ▸ Extensions. It is the host's, not a plugin's.
pub const INSTALL: &str = "web-plugin:install";

/// Discovers packages already on disk and registers each one, after the
/// built-in plugins. A package that does not validate is skipped.
pub fn register_installed(registry: &mut Registry) {
    let Some(dir) = directory() else { return };
    for package in load(&dir) {
        if let Err(error) = registry.register_package(package) {
            eprintln!("cordis-desktop: plugins: {error}");
        }
    }
}

/// Text a page or a manifest may hand the host: `min..=max` characters,
/// and no control character.
fn fits(text: &str, min: usize, max: usize) -> bool {
    let count = text.chars().count();
    (min..=max).contains(&count) && !text.chars().any(char::is_control)
}

/// Serialised JSON made safe to place in a script: no `<` can close the
/// `<script>` it is in.
fn script_safe(json: &str) -> String {
    json.replace('<', "\\u003c")
}

/// Deletes an installed package. The caller unregisters it and forgets its storage.
pub fn remove_installed(id: &str) -> Result<(), &'static str> {
    let root = directory().ok_or("unreadable")?;
    uninstall(id, &root)
}
