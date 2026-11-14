//! Shared window chrome for Windows and macOS.
//!
//! Three layers, and this crate is only the first:
//!
//! - **UI.** [`layout`] is the geometry of the workspace the Mac app already
//!   shows. With the `gpui` feature, [`ChromeView`] paints that chrome. The
//!   feature is off by default, so the commit gate does not compile a UI toolkit.
//! - **Terminal.** The cell grid is a hole ([`Role::Terminal`]). `tether-render`
//!   draws it. This crate does not depend on that renderer, and that renderer
//!   does not depend on this crate.
//! - **Platform services.** The window, menus, traffic lights, iCloud, Keychain
//!   and the credential extension stay in the host. The host passes
//!   [`Workspace::leading_reserve`] for the strip it paints itself. This crate
//!   does not open a window.

mod chrome;
mod form;
mod frame;
mod icon;
mod line;
pub mod panel;

#[cfg(feature = "gpui")]
mod editing;
#[cfg(feature = "gpui")]
mod field;
#[cfg(feature = "gpui")]
mod icons;
#[cfg(feature = "gpui")]
mod paint;
#[cfg(feature = "gpui")]
mod panel_view;
#[cfg(feature = "gpui")]
pub mod picking;
#[cfg(feature = "gpui")]
mod settings;
#[cfg(feature = "gpui")]
mod view;

pub use chrome::Chrome;
pub use form::{Footer, Group, Page, Row, RowAction, SectionRow, SettingsEvent, Slot, Tone};
pub use frame::{
    Canvas, Frame, Hit, Kind, Placement, Rect, Region, Role, Side, Tab, Workspace, layout,
};
pub use icon::Icon;
pub use line::Line;

#[cfg(feature = "gpui")]
pub use editing::edit;
#[cfg(feature = "gpui")]
pub use field::{FieldEvent, FormStyle, TextField};
#[cfg(feature = "gpui")]
pub use icons::{Assets, Drawn, Style, Symbols};
#[cfg(feature = "gpui")]
pub use paint::tip;
#[cfg(feature = "gpui")]
pub use panel_view::{
    PanelSymbols, PanelView, panel_busy, panel_button, panel_mark, panel_symbols, panel_toolbar,
};
#[cfg(feature = "gpui")]
pub use settings::{SettingsInk, SettingsView};
#[cfg(feature = "gpui")]
pub mod settings_metrics {
    pub use crate::settings::{APP_ICON, HEIGHT, MIN_HEIGHT, MIN_WIDTH, SIDEBAR, WIDTH};
}
#[cfg(feature = "gpui")]
pub use view::{
    AccessoryButton, ChromeEvent, ChromeView, Dragging, HostRow, Ink, Mark, Note, Notes, Picker,
    Presence, Rename, host_picker_frame, notes_frame,
};

/// The boundary in executable form, beside the `cargo tree` check.
pub const BOUNDARY: &str = "tether-ui paints shared chrome, leaves the terminal and plugin surfaces empty, and leaves the window and platform services to the host";
