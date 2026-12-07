//! The shared chrome, painted with GPUI: the workspace's tabs, status line
//! and pickers ([`ChromeView`]), Settings, plugin panels and menus. What is
//! painted is `cordis-ui`'s data. The terminal rect stays empty, and the
//! window and platform services stay the host's: this crate opens no window.

mod caption;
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

pub use caption::{CaptionActions, CaptionHitTest};
pub use editing::edit;
pub use field::{FieldEvent, FormStyle, Keyboard, TextField};
pub use icons::{Assets, Drawn, Style, Symbols};
pub use menu_view::{MenuView, menu_view_height};
#[cfg(windows)]
pub use paint::TooltipLayout;
pub use paint::{MONO_FONT, selection_outline, tip, tip_card};
pub use pane_state::{pane_state, pane_state_with_fill};
#[cfg(windows)]
pub use panel_view::PanelInk;
pub use panel_view::{
    PanelContrast, PanelSymbols, PanelView, panel_busy, panel_button, panel_ink,
    panel_ink_for_appearance, panel_mark, panel_symbols, panel_toolbar,
};
pub use settings::{PhoneSettings, SettingsInk, SettingsView};
pub mod settings_metrics {
    pub use crate::settings::{
        APP_ICON, HEIGHT, MIN_HEIGHT, MIN_WIDTH, SIDEBAR, WIDTH, WINDOWS_MIN_HEIGHT,
        WINDOWS_MIN_WIDTH,
    };
}
#[cfg(windows)]
pub use view::note_card_frames;
pub use view::{
    AccessoryButton, ChromeEvent, ChromeView, Contrast, Dragging, HostAction, HostRow, Ink, Mark,
    MenuItem, Note, Notes, PhoneChrome, PhoneColors, PhoneCommand, Pick, Picker, Presence, Rename,
    TerminalChoice, TerminalGroup, host_picker_frame, is_dark, notes_frame,
};
