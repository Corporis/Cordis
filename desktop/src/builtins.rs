//! The plugins that ship inside the app.
//!
//! The one place a plugin is named. Each is registered like any other and
//! reaches the window only through `tether-plugin`; turning one off in
//! Settings ▸ Extensions is the same as for any other.

use std::sync::Arc;

use tether_desktop_core::plugins::Registry;

pub(crate) fn registry() -> Registry {
    let mut registry = Registry::default();
    if let Err(error) = registry.register(Arc::new(tether_plugin_ports::Ports::default())) {
        eprintln!("tether-desktop: {error}");
    }
    if let Err(error) = registry.register(Arc::new(tether_plugin_tmux::Tmux::default())) {
        eprintln!("tether-desktop: {error}");
    }
    if let Err(error) = registry.register(Arc::new(tether_plugin_files::plugin())) {
        eprintln!("tether-desktop: {error}");
    }
    registry
}
