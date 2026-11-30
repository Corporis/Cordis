//! A platform this view does not attach a surface on: neither a Mac's
//! layer nor a Windows child window. No surface is made, so a host says so
//! and the terminal rect stays empty.

use std::sync::Arc;

use tether_render::RenderError;

use crate::RenderSurface;
use crate::model::grid::Area;

/// No surface can be made here: [`ChildSurface::attach`] always says so.
pub struct ChildSurface {
    _none: (),
}

impl ChildSurface {
    pub fn attach(_window: &gpui::Window) -> Result<Self, String> {
        Err("no terminal surface on this platform".to_owned())
    }

    pub(crate) fn render_surface(&self) -> Result<Arc<RenderSurface>, RenderError> {
        Err(RenderError::Surface("no terminal surface on this platform".into()))
    }

    pub(crate) fn prepare_draw(&self) {}

    pub(crate) fn set_translucent(&self, _translucent: bool) {}

    pub(crate) fn shown(&self) -> bool {
        false
    }

    pub(crate) fn place(&self, _rect: Area, _scale: f32, _visible: bool) {}

    pub(crate) fn reveal(&self, _terminal: Area, _holes: &[Area]) {}

    pub(crate) fn hide(&self) {}

    pub(crate) fn preedit(&self, _marked: &str, _caret: Area, _row: f32, _scale: f32) {}
}
