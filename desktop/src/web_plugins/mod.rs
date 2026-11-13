//! Web plugins installed after shipment.
//!
//! A package is a manifest plus HTML, CSS and JavaScript. The host copies
//! it under application support, registers it after the built-in plugins,
//! and opens panel pages when shown. Status contributions also keep a hidden
//! page alive while enabled, independently of terminal tabs. The page calls
//! `tether.call`. It does not load native code. The script runner is the
//! `web` feature; without it a package still installs and its page stays
//! idle. On a Mac the app shows the page in the inspector. The files that
//! page may read are decided here, before any web view is opened.

#[cfg(test)]
mod fixtures;
mod gateway;
mod manifest;
#[cfg(all(feature = "gui", target_os = "macos"))]
mod network;
mod package;
#[cfg(any(test, feature = "web"))]
mod panel;
mod plugin;
mod serve;

pub use serve::{
    MAX_IPC, PAGE_CONTEXT, PAGE_SHOWN, bridge_script, dispatch, event_script, navigation_allowed,
    page_url, read_asset, unavailable,
};

/// The headless runner. The Mac app shows the page in a web view instead,
/// so this module stays out of that compile.
#[cfg(all(feature = "web", not(all(feature = "gui", target_os = "macos"))))]
mod page;

#[doc(hidden)]
pub use package::fuzzing;
pub use package::{
    directory, from_command_line, ids_on_disk, install, install_latest_release, load, uninstall,
    update,
};

use crate::plugins::Registry;

/// The Install button on Settings ▸ Extensions. It is the host's, not a plugin's.
pub const INSTALL: &str = "web-plugin:install";

/// Discovers packages already on disk and registers each one. A package
/// that does not validate is skipped. What was registered before this is
/// built in; what is registered from here on is a package.
pub fn register_installed(registry: &mut Registry) {
    registry.seal_builtins();
    let Some(dir) = directory() else { return };
    for plugin in load(&dir) {
        if let Err(error) = registry.register(plugin) {
            eprintln!("tether-desktop: plugins: {error}");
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
