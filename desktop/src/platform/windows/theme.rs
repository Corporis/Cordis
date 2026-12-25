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

    #[test]
    #[ignore = "requires Windows 11 and a desktop compositor"]
    fn the_native_frame_follows_the_scheme_after_fullscreen_and_restore() {
        use std::{cell::RefCell, rc::Rc, time::Duration};

        use crate::pane::{apply_window_look, track_native_frame};
        use cordis_desktop_core::{appearance::Scheme, quick::TerminalAppearance};
        use gpui::WindowBackgroundAppearance;
        use gpui::{
            AppContext, Bounds, Empty, TitlebarOptions, WindowBounds, WindowOptions, point, px,
            size,
        };
        use windows_sys::Win32::Foundation::{HWND, RECT};
        use windows_sys::Win32::Graphics::Dwm::{
            DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
        };
        use windows_sys::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_TOPMOST, IsZoomed, SW_MAXIMIZE, SW_RESTORE, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOSIZE, SetWindowPos, ShowWindow,
        };

        const SETTLE: Duration = Duration::from_millis(140);
        if !crate::tests::in_compositor_process() {
            return;
        }

        fn frame_pixel(hwnd: HWND) -> Option<u32> {
            let mut frame = RECT::default();
            // SAFETY: this reads the fixture window's outer left border.
            unsafe {
                if DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                    (&raw mut frame).cast(),
                    size_of::<RECT>() as u32,
                ) < 0
                {
                    return None;
                }
                let dc = GetDC(std::ptr::null_mut());
                if dc.is_null() {
                    return None;
                }
                let pixel = GetPixel(dc, frame.left, (frame.top + frame.bottom) / 2);
                ReleaseDC(std::ptr::null_mut(), dc);
                (pixel != u32::MAX).then_some(pixel)
            }
        }

        let result = Rc::new(RefCell::new(None));
        let completed = Rc::clone(&result);
        gpui_platform::application().run(move |cx| {
            cordis_ui_gpui::AppTokens::set(cordis_ui_gpui::Tokens::plain(true), cx);
            let dark = TerminalAppearance { scheme: Scheme::Dark, ..Default::default() };
            let light = TerminalAppearance { scheme: Scheme::Light, ..dark };
            apply_window_look(dark, None, cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            crate::settings_window::corporis_window::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(120.0), px(120.0)),
                        size(px(500.0), px(320.0)),
                    ))),
                    titlebar: Some(TitlebarOptions {
                        appears_transparent: true,
                        title: Some("Cordis frame test".into()),
                        ..Default::default()
                    }),
                    window_background: WindowBackgroundAppearance::Blurred,
                    focus: false,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let handle = super::super::hwnd(window).expect("Windows test window").addr();
                    window
                        .spawn(cx, async move |cx| {
                            let hwnd = handle as HWND;
                            // SAFETY: keep only the fixture window visible for pixel sampling.
                            unsafe {
                                SetWindowPos(
                                    hwnd,
                                    HWND_TOPMOST,
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
                                );
                            }
                            cx.background_executor().timer(SETTLE).await;
                            let before = frame_pixel(hwnd);
                            // SAFETY: the fixture owns this window on the current thread.
                            unsafe { ShowWindow(hwnd, SW_MAXIMIZE) };
                            let maximized = unsafe { IsZoomed(hwnd) != 0 };
                            unsafe { ShowWindow(hwnd, SW_RESTORE) };

                            cx.update(|window, _| window.toggle_fullscreen()).unwrap();
                            cx.background_executor().timer(SETTLE).await;
                            let fullscreen = cx.update(|window, _| window.is_fullscreen()).unwrap();
                            cx.update(|window, _| window.toggle_fullscreen()).unwrap();
                            cx.background_executor().timer(SETTLE).await;
                            let restored = cx.update(|window, _| !window.is_fullscreen()).unwrap();
                            let after = frame_pixel(hwnd);
                            cx.update(|_, cx| apply_window_look(light, Some(dark), cx)).unwrap();
                            cx.background_executor().timer(SETTLE).await;
                            let changed = frame_pixel(hwnd);
                            completed.replace(Some((
                                before, after, changed, maximized, fullscreen, restored,
                            )));
                            let _ = cx.update(|window, _| window.remove_window());
                        })
                        .detach();
                    cx.new(|cx| {
                        track_native_frame(window, cx);
                        Empty
                    })
                },
                |opened, _| {
                    opened.unwrap();
                },
            )
            .detach();
        });
        let (before, after, changed, maximized, fullscreen, restored) =
            result.borrow_mut().take().expect("native frame test finished");
        assert!(maximized && fullscreen && restored);
        let sum = |color: Option<u32>| {
            color.expect("a frame pixel").to_le_bytes()[..3]
                .iter()
                .map(|&part| u32::from(part))
                .sum::<u32>()
        };
        assert!(sum(changed) > sum(before) + 60, "{before:06x?} to {changed:06x?}");
        assert!(sum(changed) > sum(after) + 60, "{after:06x?} to {changed:06x?}");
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
