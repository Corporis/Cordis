//! What a terminal is drawn in and what the far side is told it is drawn
//! in — one choice (`Palette.chosen`), handed to every terminal view as its
//! style — and the window around it: light or dark, and Frosted Glass.

use cordis_core::terminal::Rgb;
use cordis_desktop_core::appearance::{self, Colors, Scheme};
use cordis_desktop_core::quick::TerminalAppearance;
use cordis_view::{Fonts, TerminalStyle};
use gpui::{App, WindowAppearance, WindowBackgroundAppearance};

use crate::platform;
use crate::workspace::Desktop;

/// The colours Settings chose, for a window that is dark or not. Settings'
/// light or dark wins over the window's.
fn colors(
    terminal: TerminalAppearance,
    window_dark: bool,
    contrast: Option<cordis_ui_gpui::Ink>,
) -> Colors {
    let theme = *appearance::colors(terminal.theme, terminal.scheme.is_dark(window_dark));
    if let Some(ink) = contrast {
        Colors { background: ink.surface, foreground: ink.text, cursor: ink.accent, ..theme }
    } else {
        theme
    }
}

/// How every terminal is drawn: Settings ▸ Appearance, the faces Settings
/// chose, and the chrome's accent for the selection and a hovered link.
pub(crate) fn style(terminal: TerminalAppearance, window_dark: bool, accent: u32) -> TerminalStyle {
    style_in(terminal, window_dark, accent, super::fonts::chosen())
}

/// The same, in `fonts` rather than the faces Settings chose: the
/// snapshots draw in the renderer's own and read no settings.
pub(crate) fn style_in(
    terminal: TerminalAppearance,
    window_dark: bool,
    accent: u32,
    fonts: Fonts,
) -> TerminalStyle {
    TerminalStyle {
        colors: colors(terminal, window_dark, platform::contrast_ink()).remote(),
        accent: rgb(accent),
        font_points: f32::from(terminal.font_points),
        fonts,
        padding: f32::from(terminal.padding),
        glass: glass(terminal),
    }
}

/// What is under the grid: the palette's background, and how opaque.
pub(crate) fn backdrop(terminal: TerminalAppearance, window_dark: bool) -> (u32, f32) {
    (
        colors(terminal, window_dark, platform::contrast_ink()).background,
        glass(terminal).unwrap_or(1.0),
    )
}

/// Frosted Glass's opacity, unless the system asks for an opaque window.
pub(crate) fn glass(terminal: TerminalAppearance) -> Option<f32> {
    appearance::glass(
        terminal.theme,
        terminal.opacity,
        platform::opaque_required() || !platform::GLASS,
    )
}

fn rgb(hex: u32) -> Rgb {
    Rgb::new((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// The workspace window's background: blurred under glass, else opaque.
pub(crate) fn window_background(terminal: TerminalAppearance) -> WindowBackgroundAppearance {
    if glass(terminal).is_some() {
        WindowBackgroundAppearance::Blurred
    } else {
        WindowBackgroundAppearance::Opaque
    }
}

#[cfg(windows)]
pub(crate) struct WindowScheme(Scheme);

#[cfg(windows)]
impl gpui::Global for WindowScheme {}

#[cfg(windows)]
pub(crate) fn track_native_frame<T: 'static>(window: &mut gpui::Window, cx: &mut gpui::Context<T>) {
    let apply = |window: &gpui::Window, cx: &App| {
        let dark = cx.try_global::<WindowScheme>().and_then(|scheme| scheme.0.forced());
        let contrast = cx
            .try_global::<cordis_ui_gpui::PanelContrast>()
            .map_or_else(|| platform::contrast_ink().is_some(), |contrast| contrast.0.is_some());
        platform::set_frame_appearance(window, dark, contrast);
    };
    apply(window, cx);
    let update = move |_: &mut T, window: &mut gpui::Window, cx: &mut gpui::Context<T>| {
        apply(window, cx);
    };
    cx.observe_global_in::<WindowScheme>(window, update).detach();
    cx.observe_global_in::<cordis_ui_gpui::PanelContrast>(window, update).detach();
    cx.observe_window_activation(window, update).detach();
}

pub(crate) fn system_window_appearance(fallback: WindowAppearance) -> WindowAppearance {
    #[cfg(windows)]
    if let Some(dark) = platform::system_dark() {
        return if dark { WindowAppearance::Dark } else { WindowAppearance::Light };
    }
    fallback
}

pub(crate) fn effective_window_appearance(
    system: WindowAppearance,
    #[cfg_attr(not(windows), allow(unused_variables))] cx: &App,
) -> WindowAppearance {
    #[cfg(windows)]
    if let Some(WindowScheme(scheme)) = cx.try_global::<WindowScheme>()
        && let Some(preferred) = preferred_appearance(*scheme)
    {
        return preferred;
    }
    system_window_appearance(system)
}

fn preferred_appearance(scheme: Scheme) -> Option<WindowAppearance> {
    scheme.forced().map(|dark| if dark { WindowAppearance::Dark } else { WindowAppearance::Light })
}

/// Settings ▸ Appearance on the app and the workspace window: light or dark
/// for every window (`preferredColorScheme`), and the workspace's glass.
pub(crate) fn apply_window_look(
    terminal: TerminalAppearance,
    previous: Option<TerminalAppearance>,
    cx: &mut App,
) {
    #[cfg(windows)]
    if previous.is_none_or(|old| old.scheme != terminal.scheme) {
        // GPUI's Windows backend reports the system scheme and has no override.
        cx.set_global(WindowScheme(terminal.scheme));
        platform::set_quick_look_scheme(terminal.scheme.forced());
    }
    #[cfg(not(windows))]
    cx.set_window_appearance(preferred_appearance(terminal.scheme));
    let background = window_background(terminal);
    // The canvas supplies the tint. A tint adjustment can keep the existing
    // native blur, avoiding a refresh of the backdrop on every step.
    if cfg!(windows) && previous.is_some_and(|old| window_background(old) == background) {
        return;
    }
    for window in cx.windows() {
        if window.downcast::<Desktop>().is_none() {
            continue;
        }
        let applied =
            window.update(cx, |_, window, _| window.set_background_appearance(background));
        if let Err(error) = applied {
            eprintln!("cordis-desktop: window background: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use cordis_desktop_core::appearance::{SOFT_DARK, SOFT_LIGHT, Theme};

    use super::*;

    #[test]
    fn a_terminal_is_drawn_in_the_colours_settings_chose_for_the_window() {
        let soft = TerminalAppearance { theme: Theme::Soft, ..Default::default() };
        assert_eq!(colors(soft, true, None).remote(), SOFT_DARK.remote());
        assert_eq!(colors(soft, false, None).remote(), SOFT_LIGHT.remote());
        // Settings' Light wins over a dark window.
        let light = TerminalAppearance { scheme: Scheme::Light, ..soft };
        assert_eq!(colors(light, true, None).remote(), SOFT_LIGHT.remote());
        assert_eq!(style(soft, true, 0x0A84FF).accent, Rgb::new(0x0A, 0x84, 0xFF));
    }

    #[test]
    fn terminal_contrast_uses_system_defaults_and_keeps_ansi_colors() {
        let soft = TerminalAppearance { theme: Theme::Soft, ..Default::default() };
        let contrast = cordis_ui_gpui::Ink {
            surface: 0xFFF9E5,
            text: 0x231204,
            accent: 0x0000A0,
            ..cordis_ui_gpui::Ink::for_dark(false)
        };
        let colors = colors(soft, true, Some(contrast));
        assert_eq!(colors.background, contrast.surface);
        assert_eq!(colors.foreground, contrast.text);
        assert_eq!(colors.cursor, contrast.accent);
        assert_eq!(colors.ansi, SOFT_DARK.ansi);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires Windows 11 and a desktop compositor"]
    fn the_native_frame_follows_the_scheme_after_fullscreen_and_restore() {
        use std::{cell::RefCell, rc::Rc, time::Duration};

        use gpui::{
            AppContext, Bounds, Empty, TitlebarOptions, WindowBounds, WindowOptions, point, px,
            size,
        };
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Foundation::{HWND, RECT};
        use windows_sys::Win32::Graphics::Dwm::{
            DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
        };
        use windows_sys::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HWND_TOPMOST, IsZoomed, SW_MAXIMIZE, SW_RESTORE, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOSIZE, SetWindowPos, ShowWindow,
        };

        const CHILD: &str = "CORDIS_NATIVE_FRAME_TEST_CHILD";
        const NAME: &str =
            "pane::look::tests::the_native_frame_follows_the_scheme_after_fullscreen_and_restore";
        const SETTLE: Duration = Duration::from_millis(140);
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([NAME, "--exact", "--ignored", "--test-threads=1"])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success(), "native frame test exited with {status}");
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
            cx.set_global(cordis_ui_gpui::PanelContrast(None));
            let dark = TerminalAppearance { scheme: Scheme::Dark, ..Default::default() };
            let light = TerminalAppearance { scheme: Scheme::Light, ..dark };
            apply_window_look(dark, None, cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.open_window(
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
                move |window, cx| {
                    let RawWindowHandle::Win32(handle) = window.window_handle().unwrap().as_raw()
                    else {
                        unreachable!("Windows test window");
                    };
                    let handle = handle.hwnd.get();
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
            )
            .unwrap();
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
