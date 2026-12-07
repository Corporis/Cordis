//! Keep the native vertical wheel data while GPUI dispatches the event.

use std::cell::Cell;

use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::SystemServices::MK_SHIFT;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_GETWHEELSCROLLLINES, SystemParametersInfoW, WHEEL_DELTA, WM_MOUSEHWHEEL, WM_MOUSEWHEEL,
    WM_NCDESTROY,
};

#[derive(Clone, Copy)]
struct VerticalWheel {
    delta: i16,
    shift: bool,
    setting: u32,
}

impl VerticalWheel {
    fn from_message(wparam: WPARAM, setting: u32) -> Self {
        Self { delta: (wparam >> 16) as i16, shift: wparam as u32 & MK_SHIFT != 0, setting }
    }

    fn rows(self, page: u16) -> f32 {
        // Windows encodes "one screen at a time" as UINT_MAX.
        let rows_per_step = self.setting.min(u32::from(page.max(1)));
        f32::from(self.delta) / WHEEL_DELTA as f32 * rows_per_step as f32
    }
}

thread_local! {
    static WHEEL: Cell<Option<(HWND, VerticalWheel)>> = const { Cell::new(None) };
}

pub(super) fn attach(parent: HWND) {
    // SAFETY: the live GPUI parent belongs to the calling thread. All terminals
    // in the parent use the same subclass, with no per-terminal pointer.
    unsafe { SetWindowSubclass(parent, Some(wheel_proc), 0, 0) };
}

pub(crate) fn vertical(window: &Window, page: u16) -> Option<(f32, bool)> {
    let (parent, wheel) = WHEEL.get()?;
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return None };
    (parent == handle.hwnd.get() as HWND).then(|| (wheel.rows(page), wheel.shift))
}

pub(crate) fn system_lines() -> Option<u32> {
    let mut lines = 0u32;
    // SAFETY: the query writes one UINT to the provided buffer.
    let read =
        unsafe { SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, (&raw mut lines).cast(), 0) };
    (read != 0).then_some(lines)
}

unsafe extern "system" fn wheel_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: Windows calls this on the owner thread with the live HWND and message.
    unsafe {
        match message {
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let wheel = if message == WM_MOUSEWHEEL {
                    system_lines()
                        .map(|setting| (hwnd, VerticalWheel::from_message(wparam, setting)))
                } else {
                    None
                };
                let previous = WHEEL.replace(wheel);
                let handled = DefSubclassProc(hwnd, message, wparam, lparam);
                WHEEL.set(previous);
                handled
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(wheel_proc), id);
                DefSubclassProc(hwnd, message, wparam, lparam)
            }
            _ => DefSubclassProc(hwnd, message, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_native_wheel_keeps_fractional_steps_and_uses_the_terminal_page_size() {
        let half_up = (60 << 16) | MK_SHIFT as usize;
        let down = usize::from((-120i16) as u16) << 16;
        let wheel = VerticalWheel::from_message(half_up, 3);
        assert!(wheel.shift);
        assert_eq!(wheel.rows(24), 1.5);
        assert_eq!(VerticalWheel::from_message(half_up, 0).rows(24), 0.0);
        let wheel = VerticalWheel::from_message(down, u32::MAX);
        assert!(!wheel.shift);
        assert_eq!(wheel.rows(24), -24.0);
        assert_eq!(wheel.rows(12), -12.0);
    }
}
