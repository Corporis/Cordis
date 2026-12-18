//! Shared window chrome for Windows and macOS, as data.
//!
//! Three layers, and this crate is only the first:
//!
//! - **UI.** [`layout`] is the geometry of the workspace; panels, forms
//!   and icons are what is drawn there, named.
//!   `cordis-ui-gpui` paints them. This crate links no UI toolkit.
//! - **Terminal.** The cell grid is a hole ([`Role::Terminal`]). `cordis-render`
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
pub mod ink;
mod line;
pub mod pane;
pub mod panel;
pub mod phone;
pub mod style;

pub use chrome::Chrome;
pub use form::{Footer, Group, Page, Row, RowAction, SectionRow, SettingsEvent, Slot, Tone};
pub use frame::{
    Canvas, Form, Frame, Hit, Kind, Meter, MeterTone, Placement, Rect, Region, Role, Side, Tab,
    Workspace, layout,
};
pub use icon::Icon;
pub use ink::{Contrast, Ink, SettingsInk};
pub use line::Line;
pub use style::{PlatformStyle, Radii, Style, TerminalColors, Tokens};

/// The boundary in executable form, beside the `cargo tree` check.
pub const BOUNDARY: &str = "cordis-ui lays out shared chrome as data, leaves the terminal and plugin surfaces empty, and leaves painting, the window and platform services to others";
