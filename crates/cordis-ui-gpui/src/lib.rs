//! The shared chrome, painted with GPUI: the workspace's tabs, status line
//! and pickers ([`ChromeView`]), Settings, plugin panels and menus. What is
//! painted is `cordis-ui`'s data. The terminal rect stays empty, and the
//! window and platform services stay the host's: this crate opens no window.

mod editing;
mod field;
mod icons;
pub mod menu;
mod menu_view;
mod motion;
mod paint;
mod pane_state;
mod panel_view;
pub mod picking;
mod settings;
mod view;

pub use editing::edit;
pub use field::{FieldEvent, FormStyle, Keyboard, TextField};
pub use icons::{Assets, Drawn, Style, Symbols};
pub use menu_view::{MenuView, menu_view_height};
pub use paint::{tip, tip_card};
pub use pane_state::pane_state;
pub use panel_view::{
    PanelSymbols, PanelView, panel_busy, panel_button, panel_mark, panel_symbols, panel_toolbar,
};
pub use settings::{PhoneSettings, SettingsInk, SettingsView};
pub mod settings_metrics {
    pub use crate::settings::{APP_ICON, HEIGHT, MIN_HEIGHT, MIN_WIDTH, SIDEBAR, WIDTH};
}
pub use view::{
    AccessoryButton, ChromeEvent, ChromeView, Dragging, HostAction, HostRow, Ink, Mark, MenuItem,
    Note, Notes, PhoneChrome, PhoneColors, PhoneCommand, Pick, Picker, Presence, Rename,
    TerminalChoice, TerminalGroup, host_picker_frame, is_dark, notes_frame,
};
