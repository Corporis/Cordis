//! What only a platform can do. The workspace calls these and names no OS.

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod mac_dialog;
#[cfg(target_os = "macos")]
pub mod mac_keychain;
#[cfg(target_os = "macos")]
mod mac_menu;
#[cfg(target_os = "macos")]
mod mac_open;
#[cfg(target_os = "macos")]
mod mac_preedit;
#[cfg(target_os = "macos")]
mod mac_symbols;
#[cfg(target_os = "macos")]
pub use mac::{TerminalLayer, foreground_command, place_window};
#[cfg(target_os = "macos")]
pub use mac_dialog::ask;
#[cfg(target_os = "macos")]
pub use mac_menu::menu;
#[cfg(target_os = "macos")]
pub use mac_open::choose_file;

/// The chrome's marks as this platform draws them, or `None` for the bundled ones.
#[cfg(target_os = "macos")]
pub fn symbols() -> Option<std::sync::Arc<dyn tether_ui::Symbols>> {
    Some(std::sync::Arc::new(mac_symbols::SfSymbols::default()))
}

/// The app's own icon, `points` square, or `None` where there is none to show.
#[cfg(target_os = "macos")]
pub fn app_icon(points: f32) -> Option<std::sync::Arc<gpui::Image>> {
    mac_symbols::app_icon(f64::from(points))
}

#[cfg(not(target_os = "macos"))]
pub fn app_icon(_points: f32) -> Option<std::sync::Arc<gpui::Image>> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn symbols() -> Option<std::sync::Arc<dyn tether_ui::Symbols>> {
    None
}

#[cfg(not(target_os = "macos"))]
mod unsupported;
#[cfg(not(target_os = "macos"))]
pub use unsupported::{TerminalLayer, ask, choose_file, foreground_command, menu, place_window};

/// This device's secret store: the Mac app's keychain items.
#[cfg(target_os = "macos")]
pub use mac_keychain as secrets;
#[cfg(not(target_os = "macos"))]
pub use unsupported::secrets;

/// The library's view of this device's secret store.
pub struct DeviceKeychain;

impl tether_desktop::library::Keychain for DeviceKeychain {
    fn password(&self, id: &str) -> Result<Option<String>, String> {
        secrets::read(secrets::PASSWORDS, id)
    }

    fn remember(&self, id: &str, label: &str, password: &str) -> Result<(), String> {
        secrets::write(secrets::PASSWORDS, id, label, password)
    }

    fn forget_password(&self, id: &str) -> Result<(), String> {
        secrets::forget(secrets::PASSWORDS, id)
    }

    fn forget_credential(&self, id: &str) -> Result<(), String> {
        secrets::forget(secrets::CREDENTIALS, id)
    }
}
