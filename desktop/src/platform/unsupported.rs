//! A platform this host does not attach a terminal on yet. Windows takes a
//! child HWND; until it lands the chrome runs and the terminal rect stays
//! empty.

pub struct TerminalLayer;

impl TerminalLayer {
    pub fn attach(_window: &gpui::Window) -> Result<Self, String> {
        Err("no terminal surface on this platform yet".to_owned())
    }

    pub fn handle(&self) -> u64 {
        0
    }

    pub fn prepare_draw(&self) {}

    pub fn set_translucent(&self, _translucent: bool) {}

    pub fn place(&self, _rect: tether_ui::Rect, _scale: f32, _visible: bool) {}
    pub fn reveal(&self, _terminal: tether_ui::Rect, _hole: Option<tether_ui::Rect>) {}
    pub fn hide(&self) {}

    pub fn preedit(&self, _marked: &str, _caret: tether_ui::Rect, _row: f32, _scale: f32) {}
}

pub fn place_window(_title: &str) {}

pub fn repair_window(_title: &str) {}

pub fn install_quit_guard(_title: &str) {}

/// No quit is ever held here, so there is none to answer.
pub fn answer_terminate(_quit: bool) -> bool {
    false
}

/// No process table read here yet: whether the prompt waits is not known.
pub fn shell_waits(_shell: Option<u32>) -> Option<bool> {
    None
}

/// No process table read here yet; a chip falls back to the directory.
pub fn foreground_command(_shell: Option<u32>) -> Option<String> {
    None
}

/// No dialog surface here yet: every question goes unanswered, which a
/// caller treats as Cancel.
pub fn dismiss(_window: &gpui::Window) {}

pub fn ask(
    _window: &gpui::Window,
    _dialog: &tether_desktop::dialog::Dialog,
) -> tokio::sync::oneshot::Receiver<Option<tether_desktop::dialog::Reply>> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let _ = sender.send(None);
    receiver
}

/// No native menu here yet; nothing is chosen.
pub fn menu(_entries: &[tether_desktop::tab_menu::Entry]) -> Option<usize> {
    None
}

/// No secret store here yet: nothing is saved, nothing is found.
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
pub fn choose_file(_start: &std::path::Path) -> Option<std::path::PathBuf> {
    None
}

/// No directory panel here yet.
pub fn choose_directory(_start: &std::path::Path) -> Option<std::path::PathBuf> {
    None
}
