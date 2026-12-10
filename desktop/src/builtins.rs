//! The plugins that ship inside the app.
//!
//! The one place a plugin is named. Each is registered like any other and
//! reaches the window only through `cordis-plugin`; turning one off in
//! Settings ▸ Extensions is the same as for any other.

use std::sync::Arc;

use cordis_desktop_core::plugins::Registry;

pub(crate) fn registry() -> Registry {
    let mut registry = Registry::default();
    if let Err(error) = registry.register(Arc::new(cordis_plugin_ports::Ports::default())) {
        eprintln!("cordis-desktop: {error}");
    }
    if let Err(error) = registry.register(Arc::new(cordis_plugin_tmux::Tmux::default())) {
        eprintln!("cordis-desktop: {error}");
    }
    if let Err(error) = registry.register(Arc::new(cordis_plugin_files::plugin())) {
        eprintln!("cordis-desktop: {error}");
    }
    registry
}

/// The file browser by itself, for a snapshot to mount over a sample
/// directory: asked for here, so the scene that draws it names no plugin.
#[cfg(feature = "snapshot")]
pub(crate) fn file_browser() -> Arc<dyn cordis_plugin::Plugin> {
    Arc::new(cordis_plugin_files::plugin())
}
