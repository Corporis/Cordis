//! Native services for the Windows GPUI host.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::null;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

mod branding;
mod caption;
mod companion;
mod dialog;
mod edit;
mod file_drag;
mod files;
pub(super) mod instance;
mod local_shelf;
mod menu;
pub(crate) mod notifications;
mod placement;
mod preferences;
mod preview;
mod process;
pub(super) mod quick;
pub mod secrets;
mod ssh_link;
mod taskbar;
mod theme;
mod tray;
pub(super) mod web_page;

pub(crate) use branding::{set_window_icon, settings_icon};
pub(crate) use caption::{caption_action, caption_bounds, show_window_menu};
pub(crate) use companion::{companion_service, companion_settings, open_plugin_settings};
pub(crate) use dialog::ask_with_confirmation;
pub use dialog::{ask, dismiss};
pub(crate) use edit::{coordinate_file_write, edit_service, file_stamp, open_no_follow};
pub(crate) use file_drag::start_file_drag;
pub use files::{choose_directory, choose_file};
pub(crate) use files::{open_external, open_folder, reveal_file};
pub(crate) use local_shelf::LocalShelf;
pub(crate) use menu::MenuAnchor;
pub use menu::menu;
pub(crate) use placement::{restore_workspace, track_workspace};
pub use preferences::{column_width, keep_column_width, opaque_required};
pub(crate) use preferences::{contrast_ink, refresh_appearance, system_dark};
pub(crate) use preview::{quick_look, replace_quick_look, set_quick_look_scheme};
pub use process::{foreground_command, shell_waits};
pub(crate) use ssh_link::{open_ssh_link_settings, ssh_link_argument};
pub(crate) use theme::set_frame_appearance;

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn hwnd(window: &gpui::Window) -> Option<HWND> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return None };
    Some(handle.hwnd.get() as HWND)
}

fn active_window() -> HWND {
    // SAFETY: this queries the current GUI thread's active window.
    unsafe { GetActiveWindow() }
}

fn open_with_shell(target: impl AsRef<OsStr>) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let target = wide(target);
    if target[..target.len() - 1].contains(&0) {
        return false;
    }
    // SAFETY: the target is NUL terminated. Null parameters request the
    // registered default verb with no command-line arguments.
    unsafe {
        ShellExecuteW(active_window(), null(), target.as_ptr(), null(), null(), SW_SHOWNORMAL)
            as isize
            > 32
    }
}
