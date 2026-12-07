//! The view layer an application embeds: a session's screen, drawn.
//!
//! `cordis-core` hands a consumer the frontend contract — a [`ScreenFrame`]
//! and the damage since the last one — and `cordis-render` turns a frame into
//! pixels. This crate joins the two (spec §3: `cordis-view → {cordis-render,
//! cordis-core}`), so an application draws a terminal by holding a
//! [`RenderSurface`] over a native layer and handing it each frame.
//!
//! The surface takes a `CAMetalLayer` or an `HWND`, never a toolkit type
//! (spec §14). [`TerminalView`] is the whole terminal for a GPUI program: it
//! owns its child surface, fits the grid, takes keys, the input method, the
//! pointer and the wheel, and tells its host what happened through one
//! event type. Under it is what it decides with — which key sends what
//! ([`keys`]), which text a drag chooses ([`selection`]), which links open
//! ([`links`]).
//!
//! [`ScreenFrame`]: cordis_core::ScreenFrame

mod frame;
mod hints;
pub mod keys;
pub mod links;
mod model;
pub mod selection;
mod style;
mod surface;

mod platform;
mod view;
// Linked for its `font-kit` feature alone: without it GPUI's text system
// draws no glyphs. Nothing here names it.
use gpui_platform as _;

pub use frame::frame_of;
pub use model::wheel::report_wheel;
pub use platform::ChildSurface;
#[cfg(windows)]
pub use platform::{SurfaceClip, snap_device_bounds};
pub use style::{Fonts, TerminalStyle};
pub use surface::RenderSurface;
#[cfg(windows)]
pub use view::SurfaceOverlay;
pub use view::{
    LINK_HINT, LinkPlace, TerminalEvent, TerminalView, Wheel, WheelRoute, composing_keyboard,
    prefers_native_text,
};

pub use cordis_render as render;
