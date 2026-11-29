//! Files, painted with GPUI: the browser `tether-plugin-files-core` keeps,
//! drawn in the inspector, with its rows dragged into terminals and folders.

mod view;

use std::any::Any;
use std::sync::Arc;

use tether_plugin_files_core::Files;
use tether_plugin_files_core::model::Inner;

/// The plugin the host registers: the browser, painted here.
pub fn plugin() -> Files {
    Files::new(paint)
}

fn paint(inner: Arc<Inner>) -> Arc<dyn Any + Send + Sync> {
    Arc::new(view::canvas(inner))
}
