//! A platform this host has no services on yet. Its terminals' child
//! surface is `cordis_view::ChildSurface`: a child window on Windows.

pub fn place_window(_title: &str) {}

pub fn repair_window(_title: &str) {}

/// GPUI's Windows frames are not paced by a link that can stop.
pub fn restart_frames(_window: &gpui::Window) {}

pub fn install_quit_guard(_title: &str) {}

/// The system adds nothing to a terminal's menu here.
pub fn system_offers() -> Vec<cordis_desktop_core::tab_menu::SystemOffer> {
    Vec::new()
}

/// Nothing was offered, so there is nothing to pick.
pub fn perform_system_offer(_path: &[usize]) {}

/// No quit is ever held here, so there is none to answer.
pub fn answer_terminate(_quit: bool) -> bool {
    false
}

/// No process table read here yet: whether the prompt waits is not known.
#[cfg(not(windows))]
pub fn shell_waits(_shell: Option<u32>) -> Option<bool> {
    None
}

/// No process table read here yet; a chip falls back to the directory.
#[cfg(not(windows))]
pub fn foreground_command(_shell: Option<u32>) -> Option<String> {
    None
}

/// No dialog surface here yet: every question goes unanswered, which a
/// caller treats as Cancel. A phone has the system's alerts (`ios_dialog`).
#[cfg(not(any(target_os = "ios", windows)))]
pub fn dismiss(_window: &gpui::Window) {}

#[cfg(not(any(target_os = "ios", windows)))]
pub fn ask(
    _window: &gpui::Window,
    _dialog: &cordis_desktop_core::dialog::Dialog,
) -> tokio::sync::oneshot::Receiver<Option<cordis_desktop_core::dialog::Reply>> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let _ = sender.send(None);
    receiver
}

/// No native menu here yet; nothing is chosen.
#[cfg(not(windows))]
pub fn menu(_entries: &[cordis_desktop_core::tab_menu::Entry]) -> Option<usize> {
    None
}

/// No Secure Enclave here: no device key, and none can be made.
#[cfg(not(target_os = "ios"))]
pub mod device_key {
    use std::sync::Arc;

    use cordis_core::ssh::DeviceKey;

    pub fn existing() -> Option<Arc<dyn DeviceKey>> {
        None
    }

    pub fn made() -> Result<Arc<dyn DeviceKey>, String> {
        Err("this device has no secure enclave to keep a key in".into())
    }
}

/// No secret store here yet: nothing is saved, nothing is found.
#[cfg(not(any(target_os = "ios", windows)))]
pub mod secrets {
    pub const PASSWORDS: &str = "host-password";
    pub const CREDENTIALS: &str = "device-credentials";

    pub fn read(_service: &str, _account: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    pub fn write(_service: &str, _account: &str, _label: &str, _value: &str) -> Result<(), String> {
        Err("no secret store on this platform yet".into())
    }

    pub fn forget(_service: &str, _account: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn saved(_service: &str) -> Result<Vec<(String, String)>, String> {
        Ok(Vec::new())
    }
}

/// No file panel here yet.
#[cfg(not(windows))]
pub fn choose_file(_start: &std::path::Path) -> Option<std::path::PathBuf> {
    None
}

/// No directory panel here yet.
#[cfg(not(windows))]
pub fn choose_directory(_start: &std::path::Path) -> Option<std::path::PathBuf> {
    None
}
