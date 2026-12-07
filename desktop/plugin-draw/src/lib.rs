//! The inspector a plugin paints with GPUI, beside the contract
//! (`cordis_plugin`), which links no toolkit.
//!
//! The data path stays a `cordis_plugin::Panel`. A plugin that draws returns
//! one of these from `cordis_plugin::Attachment::canvas`, and the host mounts
//! it in the same column. Ports and Tmux never construct one.

use std::sync::Mutex;

use gpui::{AnyView, App};

/// Starts a Windows Shell file drag after the pointer leaves the app.
#[cfg(windows)]
pub struct WindowsFileDrag(pub fn(&gpui::Window, &App, Vec<std::path::PathBuf>));

#[cfg(windows)]
impl gpui::Global for WindowsFileDrag {}

/// Asks the mounted view to draw again.
type Redraw = Box<dyn Fn(&mut App) + Send>;

/// Builds the view on the UI thread and returns how to redraw it.
type Mount = Box<dyn Fn(&mut App) -> (AnyView, Redraw) + Send + Sync>;

/// What a drag started in a plugin's view carries: paths on the machine the
/// terminal's shell is on. A terminal that takes the drop types them as
/// words for its shell (`text::shell_quoted`), with no Return.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraggedPaths(pub Vec<String>);

/// A view the plugin built, and how the host asks it to draw again.
pub struct Canvas {
    mount: Mount,
    redraw: Mutex<Option<Redraw>>,
}

impl Canvas {
    /// `mount` builds the view on the UI thread and returns how to redraw it.
    /// The redraw closure runs on that same thread, from [`Self::redraw`].
    pub fn new(mount: impl Fn(&mut App) -> (AnyView, Redraw) + Send + Sync + 'static) -> Self {
        Self { mount: Box::new(mount), redraw: Mutex::new(None) }
    }

    /// Builds the view. A later [`Self::redraw`] reaches the one this built.
    pub fn mount(&self, cx: &mut App) -> AnyView {
        let (view, redraw) = (self.mount)(cx);
        *self.redraw.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(redraw);
        view
    }

    /// Asks the mounted view to draw again. Does nothing before [`Self::mount`].
    pub fn redraw(&self, cx: &mut App) {
        if let Some(redraw) =
            self.redraw.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_ref()
        {
            redraw(cx);
        }
    }
}
