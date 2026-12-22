//! What only a platform can do. The workspace calls these and names no OS.

use cordis_desktop_core::sync::lock;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use crate::dialog::ask_with_confirmation;
#[cfg(not(windows))]
pub(crate) use open_external as open_plugin_settings;
#[cfg(windows)]
pub(crate) use windows::LocalShelf;
#[cfg(windows)]
pub(crate) use windows::instance::{Launch, claim_instance};
#[cfg(windows)]
pub(crate) use windows::notifications;
#[cfg(windows)]
pub(crate) use windows::start_file_drag;
#[cfg(windows)]
pub(crate) use windows::web_page::PageLook;
#[cfg(windows)]
pub use windows::{choose_directory, choose_file, secrets};
#[cfg(windows)]
pub(crate) use windows::{companion_service, companion_settings, open_plugin_settings};
#[cfg(windows)]
pub(crate) use windows::{open_external, open_folder, reveal_file};
#[cfg(windows)]
pub(crate) use windows::{open_ssh_link_settings, ssh_link_argument};
#[cfg(windows)]
pub(crate) use windows::{refresh_appearance, set_frame_appearance, system_dark};

// A phone has no Apple services to ask a paired device through: only the
// stand-in that says so is reached there.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod device_code;
pub use device_code::{CodeProblem, DeviceCode, device_code};

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod apple_device_key;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod apple_keychain;
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple_page_isolation;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod mac_columns;
#[cfg(target_os = "macos")]
mod mac_container;
#[cfg(target_os = "macos")]
pub use mac_container::adopt_container;
#[cfg(target_os = "macos")]
mod mac_folders;
/// Folders the person chose in an open panel, kept across launches: a
/// Mac's sandbox reaches nothing else outside its container.
#[cfg(target_os = "macos")]
pub use mac_folders::{decline_home, keep_folder, reach_kept_folders};

/// Nothing to reach again: everywhere else a folder is simply there.
#[cfg(not(target_os = "macos"))]
pub fn reach_kept_folders() {}

#[cfg(not(target_os = "macos"))]
pub fn keep_folder(_folder: &std::path::Path) -> Result<(), String> {
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn decline_home() -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) mod mac_instance;
#[cfg(target_os = "macos")]
mod mac_menu;
#[cfg(target_os = "macos")]
mod mac_open;
#[cfg(target_os = "macos")]
mod mac_quick;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) mod notifications;
#[cfg(any(target_os = "macos", target_os = "ios", windows))]
mod plugin_page;
#[cfg(target_os = "macos")]
pub(crate) use mac_quick::{keep_frame, sync_fullscreen_glass};
#[cfg(target_os = "macos")]
mod mac_quicklook;
#[cfg(target_os = "macos")]
pub(crate) use mac_quicklook::quick_look;
#[cfg(windows)]
pub(crate) use windows::{quick_look, replace_quick_look, set_quick_look_scheme};
#[cfg(not(windows))]
pub(crate) fn replace_quick_look(_expected: &[String], paths: &[String]) -> bool {
    quick_look(paths)
}
/// No previewer here: nothing is shown, and none was open.
#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) fn quick_look(_paths: &[String]) -> bool {
    false
}
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple_services;
#[cfg(target_os = "macos")]
mod mac_services;
#[cfg(target_os = "macos")]
mod mac_stall_sample;
#[cfg(target_os = "macos")]
pub(crate) use mac_stall_sample::{in_front, sample_stall};
/// Nothing reads another thread's stacks here: a stall is its label only.
#[cfg(not(target_os = "macos"))]
pub(crate) fn sample_stall(_into: &std::path::Path) -> Option<std::process::Child> {
    None
}
/// Nothing here says which window is in front from off the main thread:
/// whether the app last heard it was is all there is.
#[cfg(not(target_os = "macos"))]
pub(crate) fn in_front() -> Option<bool> {
    None
}
#[cfg(target_os = "macos")]
mod mac_symbols;
#[cfg(target_os = "macos")]
mod mac_titlebar;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use apple_services::{apple_service, load_apple_services};
#[cfg(target_os = "macos")]
pub(crate) use mac_services::coordinate_file_write;
#[cfg(target_os = "macos")]
pub(crate) fn edit_service(request: &serde_json::Value) -> Option<serde_json::Value> {
    apple_service(request).and_then(Result::ok)
}
#[cfg(windows)]
pub(crate) use windows::{coordinate_file_write, edit_service, file_stamp, open_no_follow};
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
pub fn apple_service(_request: &serde_json::Value) -> Option<Result<serde_json::Value, String>> {
    None
}
#[cfg(target_os = "macos")]
pub use mac::exclude_from_backup;
#[cfg(target_os = "macos")]
pub use mac::{
    answer_terminate, foreground_command, install_quit_guard, opaque_required, place_window,
    repair_window, restart_frames, round_corners, shell_waits,
};

/// Windows rounds a pop-up's corners itself (DWM). A phone opens no
/// pop-up window.
#[cfg(windows)]
pub fn round_corners(_window: &gpui::Window, _radius: f32) {}
#[cfg(target_os = "macos")]
pub(crate) use mac::{
    companion_service, companion_settings, open_external, open_folder, open_no_follow, reveal_file,
};

#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) fn open_external(_url: &str) -> bool {
    false
}

#[cfg(target_os = "macos")]
pub(crate) use mac::dock_badge;

#[cfg(windows)]
pub(crate) use windows::quick::show_taskbar_progress;

#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) fn dock_badge(_label: Option<&str>) {}

#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) fn open_folder(_path: &std::path::Path) -> bool {
    false
}

/// Whether [`reveal_file`] has a file manager to show a file in.
pub(crate) const REVEALS_FILES: bool = cfg!(any(target_os = "macos", windows));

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
#[cfg(not(any(target_os = "macos", windows)))]
pub fn opaque_required() -> bool {
    false
}
#[cfg(any(windows, target_os = "macos"))]
pub use crate::dialog::{ask, dismiss};
#[cfg(target_os = "macos")]
pub use mac_columns::{column_width, keep_column_width};
#[cfg(target_os = "macos")]
pub(crate) use mac_menu::{
    about, add_character_palette, hide_app, perform_system_offer, system_offers,
};
#[cfg(target_os = "macos")]
pub use mac_titlebar::titlebar_double_click;

#[cfg(windows)]
pub use windows::{column_width, keep_column_width, opaque_required};
#[cfg(windows)]
pub(crate) use windows::{contrast_ink, restore_workspace, track_workspace};

#[cfg(not(windows))]
pub(crate) fn contrast_ink() -> Option<cordis_ui_gpui::Ink> {
    None
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn column_width(_side: cordis_ui::Side) -> Option<f32> {
    None
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn keep_column_width(_side: cordis_ui::Side, _width: f32) {}

/// The caption is the system's elsewhere; a double click on the strip zooms.
#[cfg(not(target_os = "macos"))]
pub fn titlebar_double_click(window: &gpui::Window) {
    window.zoom_window();
}
#[cfg(target_os = "macos")]
pub use mac_open::{allow_directory, choose_directory, choose_file};
/// Only a Mac's sandbox needs a folder allowed; elsewhere this is the ordinary panel.
#[cfg(not(target_os = "macos"))]
pub fn allow_directory(start: &std::path::Path, _message: &str) -> Option<std::path::PathBuf> {
    choose_directory(start)
}
#[cfg(any(target_os = "macos", target_os = "ios", windows))]
pub(crate) use plugin_page::PageView;

/// The web packages this app bundle carries (`Contents/Resources/Plugins`):
/// none for a binary run outside one.
#[cfg(target_os = "macos")]
pub fn bundled_plugins() -> Option<std::path::PathBuf> {
    let contents = std::env::current_exe().ok()?.parent()?.parent()?.to_path_buf();
    let plugins = contents.join("Resources/Plugins");
    (contents.file_name()? == "Contents" && plugins.is_dir()).then_some(plugins)
}

/// The chrome's marks as this platform draws them, or `None` for the bundled ones.
#[cfg(target_os = "macos")]
pub fn symbols() -> Option<std::sync::Arc<dyn cordis_ui_gpui::Symbols>> {
    Some(std::sync::Arc::new(mac_symbols::SfSymbols::default()))
}

/// The app's own icon, `points` square, or `None` where there is none to show.
#[cfg(target_os = "macos")]
pub fn app_icon(points: f32) -> Option<std::sync::Arc<gpui::Image>> {
    mac_symbols::app_icon(f64::from(points))
}

#[cfg(windows)]
pub(crate) use windows::{
    caption_action, caption_bounds, set_window_icon, settings_icon, show_window_menu,
};

#[cfg(not(any(target_os = "macos", windows)))]
pub fn app_icon(_points: f32) -> Option<std::sync::Arc<gpui::Image>> {
    None
}

#[cfg(target_os = "ios")]
mod ios_dialog;
#[cfg(target_os = "ios")]
pub use ios_dialog::{ask, dismiss};
#[cfg(target_os = "ios")]
mod ios_activity;
#[cfg(target_os = "ios")]
mod ios_palette;
#[cfg(target_os = "ios")]
mod ios_pinch;
#[cfg(target_os = "ios")]
pub use ios_pinch::install as install_pinch;
#[cfg(target_os = "ios")]
mod ios_sheet;
#[cfg(target_os = "ios")]
mod ios_symbols;

/// A phone's chrome in the system's colours, light or dark; `None` where
/// the chrome is drawn in the terminal theme's.
#[cfg(target_os = "ios")]
pub fn phone_ink(
    dark: bool,
    elevated: bool,
) -> Option<(cordis_ui_gpui::Ink, cordis_ui_gpui::PhoneColors)> {
    Some(ios_palette::phone_ink(dark, elevated))
}

#[cfg(not(target_os = "ios"))]
pub fn phone_ink(
    _dark: bool,
    _elevated: bool,
) -> Option<(cordis_ui_gpui::Ink, cordis_ui_gpui::PhoneColors)> {
    None
}

/// The status bar's text and icons over the chrome: dark over a light
/// chrome, light over a dark one. Nothing where there is no status bar.
#[cfg(target_os = "ios")]
pub fn status_bar(dark: bool) {
    let style = if dark {
        gpui_ios::StatusBarContentStyle::Light
    } else {
        gpui_ios::StatusBarContentStyle::Dark
    };
    gpui_ios::ios::set_status_bar_style(style);
}

#[cfg(not(target_os = "ios"))]
pub fn status_bar(_dark: bool) {}

#[cfg(target_os = "ios")]
pub fn symbols() -> Option<std::sync::Arc<dyn cordis_ui_gpui::Symbols>> {
    Some(std::sync::Arc::new(ios_symbols::SfSymbols::default()))
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
pub fn symbols() -> Option<std::sync::Arc<dyn cordis_ui_gpui::Symbols>> {
    None
}

#[cfg(not(target_os = "macos"))]
mod unsupported;
#[cfg(not(target_os = "macos"))]
pub use unsupported::{
    answer_terminate, install_quit_guard, perform_system_offer, place_window, repair_window,
    restart_frames, system_offers,
};
#[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
pub use unsupported::{ask, dismiss};
#[cfg(not(any(target_os = "macos", windows)))]
pub use unsupported::{choose_directory, choose_file, menu};
#[cfg(not(any(target_os = "macos", windows)))]
pub use unsupported::{foreground_command, shell_waits};
#[cfg(windows)]
pub use windows::{foreground_command, shell_waits};

/// This device's own key, in its Secure Enclave (Decisions/0035).
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use apple_device_key as device_key;
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
pub use unsupported::device_key;

/// This device's secret store: its keychain items, on a Mac and an iPhone.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use apple_keychain as secrets;
#[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
pub use unsupported::secrets;

/// Whether running work and kept sessions go on while the app is away, as
/// the system's continued work (`workspace/background.rs`). Only an iPhone
/// suspends an app that leaves the screen.
pub const KEEPS_IN_BACKGROUND: bool = cfg!(target_os = "ios");

/// A keyboard is connected to the phone (`GCKeyboard`): its keys stand
/// in for the key bar's.
#[cfg(target_os = "ios")]
pub fn hardware_keyboard() -> bool {
    #[link(name = "GameController", kind = "framework")]
    unsafe extern "C" {}
    let Some(class) = objc2::runtime::AnyClass::get(c"GCKeyboard") else { return false };
    // SAFETY: `+[GCKeyboard coalescedKeyboard]` takes nothing and returns
    // an object or nil.
    let keyboard: *mut objc2::runtime::AnyObject =
        unsafe { objc2::msg_send![class, coalescedKeyboard] };
    !keyboard.is_null()
}

#[cfg(not(target_os = "ios"))]
pub fn hardware_keyboard() -> bool {
    false
}

/// Whether the window can be glass. A phone's is opaque, and has no tab
/// strip to lay out: Appearance offers neither there.
pub const GLASS: bool = !cfg!(target_os = "ios");

/// Whether this device has a shell of its own, listed as a host. A phone
/// has none, and neither has a sandboxed Mac app: the App Sandbox runs only
/// Apple's own programs, so a login shell could start none of the person's
/// tools. Installed from a disk image, a Mac's app is not sandboxed, and
/// its shell is a child like any terminal's (Decisions/0041).
pub fn local_shell() -> bool {
    !cfg!(target_os = "ios") && !cordis_desktop_core::sandbox::active()
}

/// Whether This Mac is listed instead: the Mac's own shell, reached over
/// SSH through Remote Login, which runs outside the sandbox
/// (`crate::remote_login`).
pub fn this_mac() -> bool {
    cordis_desktop_core::sandbox::active()
}

/// Whether Settings lists `section` here. A phone has no shell of its own,
/// so nothing General decides, and no keyboard to bind.
pub fn shows_section(section: cordis_desktop_core::settings::Section) -> bool {
    use cordis_desktop_core::settings::Section;
    !matches!(form(), cordis_ui::Form::Phone(_))
        || !matches!(section, Section::General | Section::KeyBindings)
}

/// How the workspace is laid out here: a window, or a phone's one screen.
pub fn form() -> cordis_ui::Form {
    if cfg!(target_os = "ios") {
        cordis_ui::Form::Phone(cordis_ui::phone::Phone::default())
    } else {
        cordis_ui::Form::Desk
    }
}

// A phone's window is never closed, hidden or quit from here.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub enum CloseDecision {
    /// Close the window.
    Allow,
    /// Order it out. The sessions stay.
    Hide,
    /// Ask, then quit.
    Quit,
}

/// A menu-bar action the window answers on the next GPUI turn. A phone
/// has no menu bar to quit from.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub enum Command {
    #[cfg(target_os = "macos")]
    Reopen(Option<String>),
    Quit,
    /// The menu-bar icon's Settings… row.
    #[cfg(any(target_os = "macos", windows))]
    Settings,
    #[cfg(windows)]
    AppearanceChanged,
    #[cfg(any(target_os = "macos", target_os = "ios", windows))]
    PluginNotification {
        plugin: String,
        token: String,
    },
    /// A terminal's notification, clicked: that terminal, by its pane key.
    #[cfg(any(target_os = "macos", target_os = "ios", windows))]
    TerminalNotification(u64),
    /// Another device's notice, tapped on an iPhone: its push's payload,
    /// which names the terminal it is about.
    #[cfg(target_os = "ios")]
    OpenedNotice(serde_json::Value),
    /// `cordis://plugin/<id>`: a plugin's Live Activity or notification,
    /// tapped. Its page opens.
    OpenPlugin(String),
    /// A page to open in the browser, asked for off the window's thread.
    OpenUrl(String),
    /// A pinch on a phone: the text a step bigger (`1`) or smaller (`-1`).
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    TextStep(i8),
    /// An `ssh://` link opened: the host it names, or a new one filled in.
    OpenDestination(cordis_desktop_core::destination::Destination),
    /// `cordis://run?…`, a Shortcut's Run Command: the host it names and
    /// the command, asked about before it runs.
    RunOnHost(cordis_desktop_core::destination::Destination, String),
    #[cfg(windows)]
    OpenNamedHost(String),
    /// A Mac's terminal, offered through Handoff and tapped: its activity's
    /// `userInfo`, asked about before anything connects. An iPhone's.
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    ContinueFrom(serde_json::Value),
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
#[cfg(windows)]
pub fn attach_window(window: &gpui::Window, cx: &gpui::App) {
    windows::quick::attach(window, cx);
}
#[cfg(not(any(target_os = "macos", windows)))]
pub fn attach_window(_title: &str) {}

#[cfg(target_os = "macos")]
pub fn reveal() {
    mac_quick::reveal();
}
#[cfg(windows)]
pub(crate) use windows::quick::toggle_workspace_fullscreen;
#[cfg(windows)]
pub use windows::quick::{
    apply_preferences, close_decision, hide_for_close, present_for_question,
    reset_size as reset_quick_size, reveal,
};
#[cfg(not(any(target_os = "macos", windows)))]
pub fn reveal() {}

/// Secure keyboard entry, as Terminal's: while on, no other process reads
/// the keys typed. Called only on a change: the system counts its calls.
#[cfg(target_os = "macos")]
pub fn guard_keyboard(on: bool) {
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn EnableSecureEventInput() -> i32;
        fn DisableSecureEventInput() -> i32;
    }
    // SAFETY: both take nothing and only count; calls are paired by the caller.
    unsafe {
        if on {
            EnableSecureEventInput();
        } else {
            DisableSecureEventInput();
        }
    }
}
#[cfg(not(target_os = "macos"))]
pub fn guard_keyboard(_on: bool) {}

#[cfg(target_os = "macos")]
pub fn apply_preferences() {
    mac_quick::apply();
}
#[cfg(not(any(target_os = "macos", windows)))]
pub fn apply_preferences() {}

/// Registers the quick terminal's chords. `true` for a slot that is set
/// and could not be registered, so whoever set it can say so.
pub fn quick_shortcuts(bindings: [Option<cordis_desktop_core::keys::KeyBinding>; 2]) -> [bool; 2] {
    #[cfg(target_os = "macos")]
    return mac_quick::shortcuts(bindings);
    #[cfg(windows)]
    return windows::quick::shortcuts(bindings);
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = bindings;
        [false, false]
    }
}

pub fn toggle_quick_terminal() {
    #[cfg(target_os = "macos")]
    mac_quick::toggle();
    #[cfg(windows)]
    windows::quick::toggle();
}

pub fn quick_key_supported(binding: &cordis_desktop_core::keys::KeyBinding) -> bool {
    #[cfg(target_os = "macos")]
    return mac_quick::key_code(binding).is_some();
    #[cfg(windows)]
    return windows::quick::hotkey(binding).is_some();
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = binding;
        false
    }
}

#[cfg(target_os = "macos")]
pub fn reset_quick_size() {
    mac_quick::reset_size();
}
#[cfg(not(any(target_os = "macos", windows)))]
pub fn reset_quick_size() {}

#[cfg(target_os = "macos")]
pub fn present_for_question() {
    mac_quick::present_for_question();
}
#[cfg(not(any(target_os = "macos", windows)))]
pub fn present_for_question() {}

#[cfg(target_os = "macos")]
pub fn close_decision() -> CloseDecision {
    mac_quick::close_decision()
}
#[cfg(not(any(target_os = "macos", windows)))]
pub fn close_decision() -> CloseDecision {
    CloseDecision::Allow
}

#[cfg(target_os = "macos")]
pub fn hide_for_close() {
    mac_quick::hide_for_close();
}
#[cfg(not(any(target_os = "macos", windows)))]
pub fn hide_for_close() {}

/// The library's view of this device's secret store.
pub struct DeviceKeychain;

impl cordis_desktop_core::library::Keychain for DeviceKeychain {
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

/// Watches for a password manager's export reaching the app, where the
/// toolkit would not pass it on (an iPhone). A Mac's services catch their own.
#[cfg(target_os = "ios")]
pub(crate) use ios_activity::{catch as catch_activities, credential_tokens};

#[cfg(not(target_os = "ios"))]
pub(crate) fn catch_activities() {}

/// The one-time tokens of exports caught since last asked.
#[cfg(not(target_os = "ios"))]
pub(crate) fn credential_tokens() -> Vec<String> {
    Vec::new()
}

/// Whether Settings is a page sheet under the status bar (`ios_sheet`).
pub(crate) const SETTINGS_SHEET: bool = cfg!(target_os = "ios");

/// Puts Settings on screen as this platform shows it: an iPhone's sheet
/// rises; elsewhere a window simply opens.
#[cfg(target_os = "ios")]
pub(crate) use ios_sheet::{dismiss as dismiss_sheet, present as present_sheet};

#[cfg(not(target_os = "ios"))]
pub(crate) fn present_sheet(_window: &gpui::Window) {}

/// Takes Settings off the screen; how long until its window can go.
#[cfg(not(target_os = "ios"))]
pub(crate) fn dismiss_sheet(_window: &gpui::Window) -> std::time::Duration {
    std::time::Duration::ZERO
}

/// Holds back any alert for `pending`: a page is sliding in or out, and an
/// alert comes up once it rests, as UIKit holds one until a push is done.
#[cfg(target_os = "ios")]
pub(crate) use ios_dialog::hold as hold_dialogs;

#[cfg(not(target_os = "ios"))]
pub(crate) fn hold_dialogs(_pending: std::time::Duration) {}

/// Whether the person asked the system for less motion: pages then change
/// in place, and menus and rows appear where they end.
#[cfg(target_os = "ios")]
pub(crate) fn reduce_motion() -> bool {
    objc2_ui_kit::UIAccessibilityIsReduceMotionEnabled()
}

#[cfg(not(target_os = "ios"))]
pub(crate) fn reduce_motion() -> bool {
    false
}

/// How far fingers spread or close before the text steps: a pinch's
/// scale, from where the last step left it, to a step or none.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn pinch_step(scale: f64) -> Option<i8> {
    const STEP: f64 = 0.15;
    if scale >= 1.0 + STEP {
        Some(1)
    } else if scale <= 1.0 / (1.0 + STEP) {
        Some(-1)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_pinch_steps_once_it_has_spread_or_closed_far_enough() {
        assert_eq!(super::pinch_step(1.0), None);
        assert_eq!(super::pinch_step(1.1), None);
        assert_eq!(super::pinch_step(1.2), Some(1));
        assert_eq!(super::pinch_step(0.9), None);
        assert_eq!(super::pinch_step(0.8), Some(-1));
    }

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
