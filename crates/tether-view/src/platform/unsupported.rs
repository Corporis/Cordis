//! A platform this view does not attach a surface on yet. Windows takes a
//! child HWND; until it lands no surface is made, so a host says so and
//! the terminal rect stays empty.

use crate::model::grid::Area;

/// No surface can be made here: [`ChildSurface::attach`] always says so.
pub struct ChildSurface {
    _none: (),
}

impl ChildSurface {
    pub fn attach(_window: &gpui::Window) -> Result<Self, String> {
        Err("no terminal surface on this platform yet".to_owned())
    }

    pub(crate) fn handle(&self) -> u64 {
        0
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
