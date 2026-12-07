//! Notification area access to the workspace while it is hidden.

use cordis_desktop_core::tab_menu::Entry;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, SetForegroundWindow, WM_NULL};

use super::menu::track;
use super::{branding, quick, wide};

pub(super) fn set(window: HWND, show: bool) -> bool {
    let mut icon = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: quick::TRAY,
        ..Default::default()
    };
    let title = wide("Cordis");
    icon.szTip[..title.len()].copy_from_slice(&title);
    if show {
        icon.hIcon = branding::shell_icon();
    }
    // SAFETY: the tray copies the initialized structure. The shared icon
    // handle stays valid for the life of the executable.
    unsafe { Shell_NotifyIconW(if show { NIM_ADD } else { NIM_DELETE }, &icon) != 0 }
}

pub(super) fn menu(window: HWND) -> Option<usize> {
    let items = [
        Entry::Item { title: "Show Main Window".into(), enabled: true, checked: false, choice: 0 },
        Entry::Item { title: "Quit Cordis".into(), enabled: true, checked: false, choice: 1 },
    ];
    // SAFETY: bringing the tray menu's owner forward lets clicks elsewhere
    // dismiss it. The wake-up message completes the tracking loop's cleanup.
    unsafe { SetForegroundWindow(window) };
    let choice = track(window, &items);
    unsafe { PostMessageW(window, WM_NULL, 0, 0) };
    choice
}
