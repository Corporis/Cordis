//! Paint shared by the Windows preview and native dialogs.

use windows_sys::Win32::Foundation::{COLORREF, HWND, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_COLOR_DEFAULT, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    DC_BRUSH, DT_CENTER, DT_END_ELLIPSIS, DT_SINGLELINE, DT_VCENTER, DrawTextW, FillRect,
    FrameRect, GetStockObject, HBRUSH, HDC, HFONT, RestoreDC, SaveDC, SelectObject, SetBkMode,
    SetDCBrushColor, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowTextLengthW, GetWindowTextW, SendMessageW, WM_GETFONT,
};

pub(super) const DARK_SURFACE: COLORREF = 0x282828;
pub(super) const DARK_TEXT: COLORREF = 0xf0f0f0;

fn frame_color(dark: Option<bool>, contrast: bool, active: bool) -> COLORREF {
    match (dark, contrast, active) {
        (_, true, _) | (None, _, _) => DWMWA_COLOR_DEFAULT,
        (Some(true), false, true) => 0x545454,
        (Some(true), false, false) => 0x383838,
        (Some(false), false, true) => 0x929292,
        (Some(false), false, false) => 0xc3c3c3,
    }
}

pub(crate) fn set_frame_appearance(window: &gpui::Window, dark: Option<bool>, contrast: bool) {
    let Some(hwnd) = super::hwnd(window) else { return };
    let color = frame_color(dark, contrast, window.is_window_active());
    // SAFETY: this is the live top-level window and DWM reads one COLORREF.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            (&raw const color).cast(),
            size_of::<COLORREF>() as u32,
        );
    }
}

pub(super) fn brush(context: HDC, color: COLORREF) -> HBRUSH {
    // SAFETY: the stock brush is owned by GDI and its colour is local to this DC.
    unsafe {
        SetDCBrushColor(context, color);
        GetStockObject(DC_BRUSH)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_native_frame_uses_system_colors_for_system_appearance_and_contrast() {
        for active in [true, false] {
            assert_eq!(frame_color(None, false, active), DWMWA_COLOR_DEFAULT);
            assert_eq!(frame_color(Some(true), true, active), DWMWA_COLOR_DEFAULT);
            assert_eq!(frame_color(Some(false), true, active), DWMWA_COLOR_DEFAULT);
        }
        assert!(frame_color(Some(true), false, true) > frame_color(Some(true), false, false));
        assert!(frame_color(Some(false), false, true) < frame_color(Some(false), false, false));
        assert!(frame_color(Some(true), false, true) < frame_color(Some(false), false, true));
    }
}

pub(super) struct ButtonState {
    pub focused: bool,
    pub default: bool,
    pub pressed: bool,
    pub disabled: bool,
}

pub(super) fn draw_button(control: HWND, context: HDC, mut bounds: RECT, button: ButtonState) {
    let face = if button.pressed { 0x484848 } else { 0x353535 };
    let border = if button.focused {
        0xe9b77f
    } else if button.default {
        0xbd8960
    } else {
        0x646464
    };
    // SAFETY: the caller supplies the live button and its current paint DC.
    unsafe {
        let state = SaveDC(context);
        if state == 0 {
            return;
        }
        FillRect(context, &bounds, brush(context, face));
        FrameRect(context, &bounds, brush(context, border));
        let mut label = vec![0; GetWindowTextLengthW(control).max(0) as usize + 1];
        let length = GetWindowTextW(control, label.as_mut_ptr(), label.len() as i32);
        let font = SendMessageW(control, WM_GETFONT, 0, 0) as HFONT;
        if !font.is_null() {
            SelectObject(context, font);
        }
        SetBkMode(context, TRANSPARENT as i32);
        SetTextColor(context, if button.disabled { 0x999999 } else { DARK_TEXT });
        bounds.left += 4;
        bounds.right -= 4;
        DrawTextW(
            context,
            label.as_ptr(),
            length,
            &mut bounds,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        RestoreDC(context, state);
    }
}
