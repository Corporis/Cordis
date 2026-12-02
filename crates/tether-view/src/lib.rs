//! The view layer an application embeds: a session's screen, drawn.
//!
//! `tether-core` hands a consumer the frontend contract — a [`ScreenFrame`]
//! and the damage since the last one — and `tether-render` turns a frame into
//! pixels. This crate joins the two (spec §3: `tether-view → {tether-render,
//! tether-core}`), so an application draws a terminal by holding a
//! [`RenderSurface`] over a native layer and handing it each frame.
//!
//! The surface takes a `CAMetalLayer` or an `HWND`, never a toolkit type
//! (spec §14). Behind the `gpui` feature, `TerminalView` is the whole
//! terminal for a GPUI program: it owns its child surface, fits the grid,
//! takes keys, the input method, the pointer and the wheel, and tells its
//! host what happened through one event type. Without the feature no UI
//! toolkit is linked; what is here is what any frontend needs — which key
//! sends what ([`keys`]), which text a drag chooses ([`selection`]), which
//! links open ([`links`]).
//!
//! [`ScreenFrame`]: tether_core::ScreenFrame

mod frame;
pub mod keys;
pub mod links;
mod model;
pub mod selection;
mod style;
mod surface;

#[cfg(feature = "gpui")]
mod platform;
#[cfg(feature = "gpui")]
mod view;
// Linked for its `font-kit` feature alone: without it GPUI's text system
// draws no glyphs. Nothing here names it.
#[cfg(feature = "gpui")]
use gpui_platform as _;

pub use frame::frame_of;
pub use model::wheel::report_wheel;
#[cfg(feature = "gpui")]
pub use platform::ChildSurface;
pub use style::{Fonts, TerminalStyle};
pub use surface::RenderSurface;
#[cfg(feature = "gpui")]
pub use view::{LinkPlace, TerminalEvent, TerminalView, Wheel, WheelRoute, composing_keyboard};

pub use tether_render as render;
