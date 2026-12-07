//! The ordinary workspace's last display, size, and maximized state.

use std::cell::RefCell;
use std::rc::Rc;

use cordis_ui::Chrome;
use gpui::{
    App, Bounds, Context, Pixels, PlatformDisplay, Point, Size, Window, WindowBounds,
    WindowVisibility, point, px, size,
};
use serde::{Deserialize, Serialize};
use windows_registry::CURRENT_USER;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW, EnumDisplayDevicesW, GetMonitorInfoW, HMONITOR,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromWindow,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EDD_GET_DEVICE_INTERFACE_NAME, GetWindowInfo, IsIconic, IsWindowVisible, WINDOWINFO,
};

use super::preferences::WORKSPACE;

const PLACEMENT: &str = "Placement";

/// Positions are in logical pixels relative to one display. Absolute
/// logical positions can overlap when two monitors have different DPI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct SavedWorkspace {
    display: String,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    maximized: bool,
}

impl SavedWorkspace {
    fn capture(window: &Window, cx: &App) -> Option<Self> {
        // A temporary overlay and a minimized or fullscreen window must not
        // replace the last ordinary frame.
        if super::quick::is_summoned() || window.visibility() != WindowVisibility::Visible {
            return None;
        }
        let handle = super::hwnd(window)?;
        // GPUI publishes visibility on the next turn. Sample native visibility
        // as well, since minimizing can already have changed the placement.
        // SAFETY: these are read-only queries on the workspace HWND.
        if unsafe { IsIconic(handle) != 0 || IsWindowVisible(handle) == 0 } {
            return None;
        }
        let frame = window.window_bounds();
        let maximized = match frame {
            WindowBounds::Windowed(_) => false,
            WindowBounds::Maximized(_) => true,
            WindowBounds::Fullscreen(_) => return None,
        };
        let mut display = window.display(cx)?;
        let bounds = frame.get_bounds();
        // GPUI's WindowBounds describes the native restore rectangle. For a
        // snapped window, save the visible frame so it reopens at that size.
        let visible = if maximized { None } else { visible_workspace_bounds(handle) };
        let relative = if let Some((monitor, relative)) = visible {
            if u64::from(display.id()) != monitor as u64 {
                display = cx
                    .displays()
                    .into_iter()
                    .find(|display| u64::from(display.id()) == monitor as u64)?;
            }
            relative
        } else {
            Bounds::new(bounds.origin - display.bounds().origin, bounds.size)
        };
        let saved = Self {
            display: display_key(display.as_ref())?,
            x: relative.origin.x.as_f32(),
            y: relative.origin.y.as_f32(),
            width: relative.size.width.as_f32(),
            height: relative.size.height.as_f32(),
            maximized,
        };
        saved.valid().then_some(saved)
    }

    fn valid(&self) -> bool {
        !self.display.is_empty()
            && [self.x, self.y, self.width, self.height].into_iter().all(f32::is_finite)
            && self.width > 0.0
            && self.height > 0.0
    }

    fn restore(&self, cx: &App) -> Option<(Rc<dyn PlatformDisplay>, WindowBounds)> {
        if !self.valid() {
            return None;
        }
        let same_display = cx.displays().into_iter().find(|display| {
            display_key(display.as_ref()).as_deref() == Some(self.display.as_str())
        });
        let matched = same_display.is_some();
        let display = same_display.or_else(|| cx.primary_display())?;
        let window = self.fit(display.bounds().origin, display.visible_bounds().size, matched);
        Some((display, window))
    }

    fn fit(&self, origin: Point<Pixels>, work: Size<Pixels>, same_display: bool) -> WindowBounds {
        let extent = size(
            px(self.width.max(Chrome::WINDOWS_MIN_WIDTH)).min(work.width),
            px(self.height.max(Chrome::WINDOWS_MIN_HEIGHT)).min(work.height),
        );
        // GPUI's Windows placement takes workspace coordinates. The display's
        // full origin is the base; the work area's size excludes the taskbar.
        let bounds = if same_display {
            let offset = point(
                px(self.x).max(px(0.0)).min(work.width - extent.width),
                px(self.y).max(px(0.0)).min(work.height - extent.height),
            );
            Bounds::new(origin + offset, extent)
        } else {
            Bounds::centered_at(Bounds::new(origin, work).center(), extent)
        };
        if self.maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }
    }
}

fn visible_workspace_bounds(window: HWND) -> Option<(HMONITOR, Bounds<Pixels>)> {
    let mut info =
        WINDOWINFO { cbSize: std::mem::size_of::<WINDOWINFO>() as u32, ..Default::default() };
    // SAFETY: the HWND belongs to the workspace and WINDOWINFO is writable.
    let (monitor, dpi) = unsafe {
        if GetWindowInfo(window, &mut info) == 0 {
            return None;
        }
        (MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), GetDpiForWindow(window))
    };
    let work_area = monitor_work_area(monitor)?;
    let scale = dpi as f32 / 96.0;
    let width = info.rcClient.right - info.rcClient.left;
    let height = info.rcClient.bottom - info.rcClient.top;
    if dpi == 0 || width <= 0 || height <= 0 {
        return None;
    }

    // GPUI adds half the nonclient extent on each axis when reading its
    // placement, then subtracts that inset when opening from saved bounds.
    let inset_x = (info.rcWindow.right - info.rcWindow.left - width) / 2;
    let inset_y = (info.rcWindow.bottom - info.rcWindow.top - height) / 2;
    let bounds = Bounds::new(
        point(
            px((info.rcWindow.left - work_area.left + inset_x) as f32 / scale),
            px((info.rcWindow.top - work_area.top + inset_y) as f32 / scale),
        ),
        size(px(width as f32 / scale), px(height as f32 / scale)),
    );
    Some((monitor, bounds))
}

pub(super) fn monitor_work_area(monitor: HMONITOR) -> Option<RECT> {
    let mut info =
        MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: the query buffer is writable, and the handle came from Win32.
    (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info.rcWork)
}

pub(crate) fn restore_workspace(cx: &App) -> Option<(Rc<dyn PlatformDisplay>, WindowBounds)> {
    let text = CURRENT_USER.open(WORKSPACE).ok()?.get_string(PLACEMENT).ok()?;
    serde_json::from_str::<SavedWorkspace>(&text).ok()?.restore(cx)
}

pub(crate) fn track_workspace<T: 'static>(window: &mut Window, cx: &mut Context<T>) {
    let latest = Rc::new(RefCell::new(SavedWorkspace::capture(window, cx)));
    let changes = Rc::clone(&latest);
    cx.observe_window_bounds(window, move |_, window, cx| {
        if let Some(saved) = SavedWorkspace::capture(window, cx) {
            changes.replace(Some(saved));
        }
    })
    .detach();
    let visibility = Rc::clone(&latest);
    cx.observe_window_visibility(window, move |_, _, window, cx| {
        if let Some(saved) = SavedWorkspace::capture(window, cx) {
            visibility.replace(Some(saved));
        }
    })
    .detach();
    let handle = window.window_handle();
    let app: &mut App = cx;
    app.on_app_quit(move |cx| {
        // Closing the native window may precede the quit callback. Keep the
        // last valid frame for that case and for a quit from Quick Terminal.
        let saved = handle
            .update(cx, |_, window, cx| SavedWorkspace::capture(window, cx))
            .ok()
            .flatten()
            .or_else(|| latest.borrow_mut().take());
        if let Some(saved) = saved {
            let result =
                serde_json::to_string(&saved).map_err(|error| error.to_string()).and_then(|text| {
                    CURRENT_USER
                        .create(WORKSPACE)
                        .and_then(|key| key.set_string(PLACEMENT, text))
                        .map_err(|error| error.to_string())
                });
            if let Err(error) = result {
                eprintln!("cordis-desktop: the Windows workspace was not remembered: {error}");
            }
        }
        std::future::ready(())
    })
    .detach();
}

fn display_key(display: &dyn PlatformDisplay) -> Option<String> {
    // GPUI uses the Windows monitor handle as this platform's display ID.
    let monitor = u64::from(display.id()) as HMONITOR;
    monitor_interface(monitor).or_else(|| display.uuid().ok().map(|id| id.to_string()))
}

fn monitor_interface(monitor: HMONITOR) -> Option<String> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: this is a writable MONITORINFOEXW with the structure size set.
    if unsafe { GetMonitorInfoW(monitor, (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>()) }
        == 0
    {
        return None;
    }
    for index in 0.. {
        let mut device = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: szDevice is NUL terminated and the output has its size set.
        let found = unsafe {
            EnumDisplayDevicesW(
                info.szDevice.as_ptr(),
                index,
                &mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        };
        if found == 0 {
            return None;
        }
        if device.StateFlags & DISPLAY_DEVICE_ACTIVE != 0 && device.DeviceID[0] != 0 {
            let end =
                device.DeviceID.iter().position(|&unit| unit == 0).unwrap_or(device.DeviceID.len());
            return Some(String::from_utf16_lossy(&device.DeviceID[..end]).to_ascii_lowercase());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved() -> SavedWorkspace {
        SavedWorkspace {
            display: "external-display".into(),
            x: 80.0,
            y: 120.0,
            width: 900.0,
            height: 600.0,
            maximized: true,
        }
    }

    #[test]
    fn a_changed_monitor_scale_or_origin_preserves_the_local_offset_and_size() {
        let frame = saved();
        let origin = point(px(-1280.0), px(-120.0));
        assert_eq!(
            frame.fit(origin, size(px(1280.0), px(900.0)), true),
            WindowBounds::Maximized(Bounds::new(
                point(px(-1200.0), px(0.0)),
                size(px(900.0), px(600.0))
            ))
        );
    }

    #[test]
    fn a_missing_display_centers_the_window_within_the_primary_work_area() {
        let frame = saved();
        let start = point(px(0.0), px(0.0));
        assert_eq!(
            frame.fit(start, size(px(1280.0), px(800.0)), false),
            WindowBounds::Maximized(Bounds::new(
                point(px(190.0), px(100.0)),
                size(px(900.0), px(600.0))
            ))
        );
        assert_eq!(
            frame.fit(start, size(px(640.0), px(440.0)), false),
            WindowBounds::Maximized(Bounds::new(start, size(px(640.0), px(440.0))))
        );
    }

    #[test]
    fn a_smaller_work_area_clamps_the_saved_position() {
        let frame = SavedWorkspace { x: 900.0, y: -64.0, maximized: false, ..saved() };
        let start = point(px(1920.0), px(-60.0));
        assert_eq!(
            frame.fit(start, size(px(1100.0), px(670.0)), true),
            WindowBounds::Windowed(Bounds::new(
                point(px(2120.0), px(-60.0)),
                size(px(900.0), px(600.0))
            ))
        );
        assert!(!SavedWorkspace { width: 0.0, ..frame }.valid());
    }

    #[test]
    fn a_saved_snap_zone_keeps_its_compact_dimensions() {
        let saved = SavedWorkspace {
            x: 640.0,
            y: 334.0,
            width: 640.0,
            height: 334.0,
            maximized: false,
            ..saved()
        };
        let origin = point(px(0.0), px(0.0));
        assert_eq!(
            saved.fit(origin, size(px(1280.0), px(668.0)), true),
            WindowBounds::Windowed(Bounds::new(
                point(px(640.0), px(334.0)),
                size(px(640.0), px(334.0))
            ))
        );
    }

    #[test]
    #[ignore = "requires the Windows desktop and GPUI compositor"]
    fn a_saved_maximized_window_opens_with_its_ordinary_restore_frame() {
        use gpui::{AppContext, Empty, TitlebarOptions, WindowKind, WindowOptions};
        use std::time::Duration;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            MINMAXINFO, SW_RESTORE, SW_SHOWMINNOACTIVE, SendMessageW, ShowWindow, WM_GETMINMAXINFO,
        };

        // GPUI cannot start a second Windows compositor in the same process.
        const CHILD: &str = "CORDIS_WORKSPACE_PLACEMENT_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let name = concat!(
                module_path!(),
                "::a_saved_maximized_window_opens_with_its_ordinary_restore_frame"
            );
            let (_, name) = name.split_once("::").unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([name, "--exact", "--ignored", "--test-threads=1"])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success(), "workspace placement test process exited with {status}");
            return;
        }

        let result = Rc::new(RefCell::new(None));
        let completed = Rc::clone(&result);
        gpui_platform::application().run(move |cx| {
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let display = cx.primary_display().expect("a Windows monitor");
            let saved =
                SavedWorkspace { display: display_key(display.as_ref()).unwrap(), ..saved() };
            let text = serde_json::to_string(&saved).unwrap();
            let stored: SavedWorkspace = serde_json::from_str(&text).unwrap();
            let (display, bounds) = stored.restore(cx).unwrap();
            let fitted = bounds.get_bounds();
            let offset = fitted.origin - display.bounds().origin;
            let expected = SavedWorkspace {
                x: offset.x.as_f32(),
                y: offset.y.as_f32(),
                width: fitted.size.width.as_f32(),
                height: fitted.size.height.as_f32(),
                ..stored
            };
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(bounds),
                    display_id: Some(display.id()),
                    kind: WindowKind::Floating,
                    titlebar: Some(TitlebarOptions {
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    app_owns_titlebar_drag: true,
                    window_min_size: Some(size(
                        px(Chrome::WINDOWS_MIN_WIDTH),
                        px(Chrome::WINDOWS_MIN_HEIGHT),
                    )),
                    focus: false,
                    ..Default::default()
                },
                move |window, cx| {
                    let handle = super::super::hwnd(window).unwrap();
                    window
                        .spawn(cx, async move |cx| {
                            let mut observed = None;
                            for _ in 0..60 {
                                observed = cx
                                    .update(|window, cx| SavedWorkspace::capture(window, cx))
                                    .ok()
                                    .flatten()
                                    .filter(|frame| frame.maximized);
                                if observed.is_some() {
                                    break;
                                }
                                cx.background_executor().timer(Duration::from_millis(16)).await;
                            }
                            // SAFETY: the test owns this window on the current thread.
                            unsafe { ShowWindow(handle, SW_RESTORE) };
                            let mut limits = MINMAXINFO::default();
                            // SAFETY: the test sends a writable MINMAXINFO to its own window.
                            unsafe {
                                SendMessageW(
                                    handle,
                                    WM_GETMINMAXINFO,
                                    0,
                                    (&mut limits as *mut MINMAXINFO) as isize,
                                );
                            }
                            let scale = cx.update(|window, _| window.scale_factor()).unwrap();
                            let restored = cx
                                .update(|window, cx| SavedWorkspace::capture(window, cx))
                                .ok()
                                .flatten();
                            // SAFETY: this minimizes only the test-owned workspace window.
                            unsafe { ShowWindow(handle, SW_SHOWMINNOACTIVE) };
                            let minimized = cx
                                .update(|window, cx| SavedWorkspace::capture(window, cx))
                                .ok()
                                .flatten();
                            completed.replace(Some((
                                expected, observed, restored, minimized, limits, scale,
                            )));
                            let _ = cx.update(|window, _| window.remove_window());
                        })
                        .detach();
                    cx.new(|_| Empty)
                },
            )
            .unwrap();
        });
        let (expected, observed, restored, minimized, limits, scale) =
            result.borrow_mut().take().expect("the test completed");
        assert!((Chrome::WINDOWS_MIN_WIDTH * scale) as i32 <= limits.ptMinTrackSize.x);
        assert!(limits.ptMinTrackSize.x <= (640.0 * scale) as i32);
        assert!((Chrome::WINDOWS_MIN_HEIGHT * scale) as i32 <= limits.ptMinTrackSize.y);
        assert!(
            limits.ptMinTrackSize.y <= (334.0 * scale) as i32,
            "minimum height {} px at {scale} scale",
            limits.ptMinTrackSize.y,
        );
        assert!(minimized.is_none());
        let observed = observed.expect("the workspace opened maximized");
        let restored = restored.expect("the window restored to its ordinary bounds");
        assert!(!restored.maximized);
        for frame in [observed, restored] {
            assert_eq!(frame.display, expected.display);
            assert!((frame.x - expected.x).abs() <= 2.0, "{frame:?}");
            assert!((frame.y - expected.y).abs() <= 2.0, "{frame:?}");
            assert!((frame.width - expected.width).abs() <= 2.0, "{frame:?}");
            assert!((frame.height - expected.height).abs() <= 2.0, "{frame:?}");
        }
    }
}
