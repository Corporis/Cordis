//! Terminal state → GPU draw.
//!
//! `cordis-terminal` produces screen state and damage; this crate turns a
//! frame into pixels. It sits beside the core, never inside it (spec §14), so
//! the core is tested headless and drawn by whatever holds this crate: the
//! GPUI view in `cordis-view`.
//!
//! What is composed (spec §4): [`wgpu`] for GPU submission, [`cosmic-text`]
//! for shaping and font fallback, [`glyphon`] for the glyph atlas, and on
//! Apple platforms CoreText for the fonts, their fallback order and the
//! outlines swash cannot read (`system_fonts`). What is
//! written here is the terminal-specific part — grid layout, cursor, damage
//! driven redraw, the theming surface (spec §14).
//!
//! This crate is headless-first: [`layout::prepare`] is pure, and its tests
//! link no UI framework and no GPU (spec §8, §15).

#[cfg(test)]
mod coverage;
mod decoration;
mod draw;
mod figures;
mod fonts;
mod frame;
mod images;
mod layout;
mod metrics;
mod outlined;
mod palette;
mod placement;
mod platform;
mod renderer;
mod shaping;
mod system_fonts;
mod text_rows;

#[cfg(feature = "diagnostics")]
#[doc(hidden)]
pub mod diagnostics;

pub use draw::{
    BgRect, Cell, CellSpan, CursorQuad, DrawList, ImageQuad, Overlay, Rgba, TextRun, handle_knobs,
};
pub use fonts::{FontFace, font_faces, register_font, resolve_fonts};
pub use frame::{Caret, Frame, Image, Name, Paint, Row, Run, RunStyle, Underline};
pub use layout::{prepare, prepare_with_overlay};
pub use metrics::FontMetrics;
pub use palette::Palette;
pub use placement::Placement;
pub use platform::NativeAttachment;
pub use renderer::{RenderError, SurfaceSize, TerminalRenderer};

/// The byte-stream boundary in executable form, restated for the
/// presentation layer.
///
/// `cordis-render` must never reach a network and must never see an SSH
/// type. It draws what a frontend contract describes — which is also why
/// `libghostty-vt`'s types stop inside `cordis-terminal` and never
/// arrive here (spec §3, §8).
pub const NO_SSH_DEPENDENCY: &str =
    "cordis-render links no SSH symbol and no UI toolkit type; it draws a frontend contract";

/// Which GPU text stack answers, for diagnostics and about screens.
///
/// Named for the same reason [`cordis_terminal::engine_description`] names
/// the VT engine: a rendering bug is reported against a stack, not against
/// "a renderer".
pub fn render_stack_description() -> &'static str {
    // The pins in `Cargo.toml` are the authority (Decisions/0016).
    "wgpu + cosmic-text + glyphon"
}
