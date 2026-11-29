//! What only a platform can do. The workspace calls these and names no OS.

use tether_desktop_core::sync::lock;

mod device_code;
pub use device_code::{CodeProblem, DeviceCode, device_code};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod mac_columns;
#[cfg(target_os = "macos")]
mod mac_dialog;
#[cfg(target_os = "macos")]
pub mod mac_keychain;
#[cfg(target_os = "macos")]
mod mac_menu;
#[cfg(target_os = "macos")]
pub(crate) mod mac_notifications;
#[cfg(target_os = "macos")]
mod mac_open;
#[cfg(target_os = "macos")]
mod mac_page;
#[cfg(target_os = "macos")]
mod mac_page_isolation;
#[cfg(target_os = "macos")]
mod mac_quick;
#[cfg(target_os = "macos")]
pub(crate) use mac_quick::keep_frame;
#[cfg(target_os = "macos")]
mod mac_quicklook;
#[cfg(target_os = "macos")]
pub(crate) use mac_quicklook::quick_look;
/// No previewer here: nothing is shown, and none was open.
#[cfg(not(target_os = "macos"))]
pub(crate) fn quick_look(_paths: &[String]) -> bool {
    false
}
#[cfg(target_os = "macos")]
mod mac_services;
#[cfg(target_os = "macos")]
mod mac_symbols;
#[cfg(target_os = "macos")]
mod mac_titlebar;
#[cfg(target_os = "macos")]
pub use mac_services::apple_service;
#[cfg(target_os = "macos")]
pub(crate) use mac_services::coordinate_file_write;
#[cfg(not(target_os = "macos"))]
pub fn apple_service(_request: &serde_json::Value) -> Option<Result<serde_json::Value, String>> {
    None
}
#[cfg(target_os = "macos")]
pub use mac::exclude_from_backup;
#[cfg(target_os = "macos")]
pub use mac::{
    answer_terminate, foreground_command, install_quit_guard, opaque_required, place_window,
    repair_window, restart_frames, shell_waits,
};
#[cfg(target_os = "macos")]
pub(crate) use mac::{
    companion_service, companion_settings, open_external, open_folder, open_no_follow, reveal_file,
};

#[cfg(not(target_os = "macos"))]
pub(crate) fn open_external(_url: &str) -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn open_folder(_path: &std::path::Path) -> bool {
    false
}

/// Whether [`reveal_file`] has a file manager to show a file in.
pub(crate) const REVEALS_FILES: bool = cfg!(any(target_os = "macos", windows));

/// Shows `path`, a file or a folder, selected in File Explorer. Explorer
/// exits 1 even when it shows it, so a started Explorer is the answer.
#[cfg(windows)]
pub(crate) fn reveal_file(path: &str) -> bool {
    use std::os::windows::process::CommandExt;
    let path = windows_path(path);
    if !std::path::Path::new(&path).exists() {
        return false;
    }
    // `/select,` takes the rest of the line as one path, quoted as written.
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{path}\""))
        .spawn()
        .is_ok()
}

/// No file manager here: nothing is shown.
#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) fn reveal_file(_path: &str) -> bool {
    false
}

/// A path as SFTP spells one on Windows (`/C:/Users/ada`), as Windows does
/// (`C:\Users\ada`). A path already in Windows' form is kept.
#[cfg(any(windows, test))]
fn windows_path(path: &str) -> String {
    let drive = |text: &str| {
        let bytes = text.as_bytes();
        bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
    };
    let path = match path.strip_prefix('/') {
        Some(rest) if drive(rest) => rest,
        _ => path,
    };
    path.replace('/', "\\")
}

#[cfg(not(target_os = "macos"))]
pub fn exclude_from_backup(_path: &std::path::Path) -> Result<(), String> {
    Ok(())
}

/// Nothing here asks for an opaque window yet.
#[cfg(not(target_os = "macos"))]
pub fn opaque_required() -> bool {
    false
}
#[cfg(target_os = "macos")]
pub use mac_columns::{column_width, keep_column_width};
#[cfg(target_os = "macos")]
pub use mac_dialog::{ask, dismiss};
#[cfg(target_os = "macos")]
pub(crate) use mac_menu::{about, add_character_palette, hide_app};
#[cfg(target_os = "macos")]
pub use mac_titlebar::titlebar_double_click;

#[cfg(not(target_os = "macos"))]
pub fn column_width(_side: tether_ui::Side) -> Option<f32> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn keep_column_width(_side: tether_ui::Side, _width: f32) {}

/// The caption is the system's elsewhere; a double click on the strip zooms.
#[cfg(not(target_os = "macos"))]
pub fn titlebar_double_click(window: &gpui::Window) {
    window.zoom_window();
}
#[cfg(target_os = "macos")]
pub use mac_menu::menu;
#[cfg(target_os = "macos")]
pub use mac_open::{choose_directory, choose_file};
#[cfg(target_os = "macos")]
pub(crate) use mac_page::PageView;

/// The chrome's marks as this platform draws them, or `None` for the bundled ones.
#[cfg(target_os = "macos")]
pub fn symbols() -> Option<std::sync::Arc<dyn tether_ui_gpui::Symbols>> {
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
pub fn symbols() -> Option<std::sync::Arc<dyn tether_ui_gpui::Symbols>> {
    None
}

#[cfg(not(target_os = "macos"))]
mod unsupported;
#[cfg(not(target_os = "macos"))]
pub use unsupported::{
    answer_terminate, ask, choose_directory, choose_file, dismiss, foreground_command,
    install_quit_guard, menu, place_window, repair_window, restart_frames, shell_waits,
};

/// This device's secret store: the Mac app's keychain items.
#[cfg(target_os = "macos")]
pub use mac_keychain as secrets;
#[cfg(not(target_os = "macos"))]
pub use unsupported::secrets;

/// What the close button does once the preference is known.
pub enum CloseDecision {
    /// Close the window.
    Allow,
    /// Order it out. The sessions stay.
    Hide,
    /// Ask, then quit.
    Quit,
}

/// A menu-bar action the window answers on the next GPUI turn.
pub enum Command {
    Quit,
    AcceptHandoff,
    #[cfg(target_os = "macos")]
    PluginNotification {
        plugin: String,
        token: String,
    },
}

struct Inbox {
    items: std::collections::VecDeque<Command>,
    waker: Option<std::task::Waker>,
}

static INBOX: std::sync::Mutex<Inbox> =
    std::sync::Mutex::new(Inbox { items: std::collections::VecDeque::new(), waker: None });

static CLOSE_ALLOWED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn inbox() -> std::sync::MutexGuard<'static, Inbox> {
    lock(&INBOX)
}

/// The next command posted from outside a GPUI update. One listener.
pub struct NextCommand;

impl std::future::Future for NextCommand {
    type Output = Command;

    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Command> {
        let mut inbox = inbox();
        if let Some(command) = inbox.items.pop_front() {
            return std::task::Poll::Ready(command);
        }
        inbox.waker = Some(cx.waker().clone());
        std::task::Poll::Pending
    }
}

pub fn push_command(command: Command) {
    let waker = {
        let mut inbox = inbox();
        inbox.items.push_back(command);
        inbox.waker.take()
    };
    if let Some(waker) = waker {
        waker.wake();
    }
}

/// The next close may finish. Set before `cx.quit()`, which closes the window again.
pub fn allow_close() {
    CLOSE_ALLOWED.store(true, std::sync::atomic::Ordering::SeqCst);
}

pub fn close_allowed() -> bool {
    CLOSE_ALLOWED.load(std::sync::atomic::Ordering::SeqCst)
}

#[cfg(target_os = "macos")]
pub fn attach_window(title: &str) {
    mac_quick::attach(title);
}
#[cfg(not(target_os = "macos"))]
pub fn attach_window(_title: &str) {}

#[cfg(target_os = "macos")]
pub fn reveal() {
    mac_quick::reveal();
}
#[cfg(not(target_os = "macos"))]
pub fn reveal() {}

#[cfg(target_os = "macos")]
pub fn apply_preferences() {
    mac_quick::apply();
}
#[cfg(not(target_os = "macos"))]
pub fn apply_preferences() {}

/// Registers the quick terminal's chords. `true` for a slot that is set
/// and could not be registered, so whoever set it can say so.
pub fn quick_shortcuts(bindings: [Option<tether_desktop_core::keys::KeyBinding>; 2]) -> [bool; 2] {
    #[cfg(target_os = "macos")]
    return mac_quick::shortcuts(bindings);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = bindings;
        [false, false]
    }
}

pub fn toggle_quick_terminal() {
    #[cfg(target_os = "macos")]
    mac_quick::toggle();
}

pub fn quick_key_supported(binding: &tether_desktop_core::keys::KeyBinding) -> bool {
    #[cfg(target_os = "macos")]
    return mac_quick::key_code(binding).is_some();
    #[cfg(not(target_os = "macos"))]
    {
        let _ = binding;
        false
    }
}

#[cfg(target_os = "macos")]
pub fn reset_quick_size() {
    mac_quick::reset_size();
}
#[cfg(not(target_os = "macos"))]
pub fn reset_quick_size() {}

#[cfg(target_os = "macos")]
pub fn present_for_question() {
    mac_quick::present_for_question();
}
#[cfg(not(target_os = "macos"))]
pub fn present_for_question() {}

#[cfg(target_os = "macos")]
pub fn close_decision() -> CloseDecision {
    mac_quick::close_decision()
}
#[cfg(not(target_os = "macos"))]
pub fn close_decision() -> CloseDecision {
    CloseDecision::Allow
}

#[cfg(target_os = "macos")]
pub fn hide_for_close() {
    mac_quick::hide_for_close();
}
#[cfg(not(target_os = "macos"))]
pub fn hide_for_close() {}

/// The library's view of this device's secret store.
pub struct DeviceKeychain;

impl tether_desktop_core::library::Keychain for DeviceKeychain {
    fn password(&self, id: &str) -> Result<Option<String>, String> {
        secrets::read(secrets::PASSWORDS, id)
    }

    fn credential(&self, id: &str) -> Result<Option<String>, String> {
        secrets::read(secrets::CREDENTIALS, id)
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

    fn keep_credential(&self, id: &str, label: &str, value: &str) -> Result<(), String> {
        secrets::write(secrets::CREDENTIALS, id, label, value)
    }
}

#[cfg(test)]
mod tests {
    use super::windows_path;

    #[test]
    fn an_sftp_path_on_windows_is_shown_in_windows_form() {
        assert_eq!(windows_path("/C:/Users/ada/report.csv"), r"C:\Users\ada\report.csv");
        assert_eq!(windows_path("C:/Users/ada"), r"C:\Users\ada");
        assert_eq!(windows_path(r"C:\Users\ada"), r"C:\Users\ada");
        // No drive: a share or a relative path keeps its shape.
        assert_eq!(windows_path("/srv/data"), r"\srv\data");
    }
}
