//! Native hit testing and activation for the app's custom caption.

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::{Bounds, Pixels, Window, WindowControlArea};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnableMenuItem, GWL_STYLE, GetClientRect, GetSystemMenu, GetWindowLongPtrW, HTCAPTION,
    HTCLIENT, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, IsIconic, IsZoomed, MF_BYCOMMAND, MF_ENABLED,
    MF_GRAYED, PostMessageW, SC_CLOSE, SC_KEYMENU, SC_MAXIMIZE, SC_MINIMIZE, SC_MOVE, SC_RESTORE,
    SC_SIZE, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_NCDESTROY, WM_NCHITTEST,
    WM_NCRBUTTONUP, WM_SYSCOMMAND, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME,
};

#[derive(Default)]
struct Layout {
    size: (i32, i32),
    dpi: u32,
    areas: Vec<(u32, RECT)>,
}

thread_local! {
    static LAYOUTS: RefCell<HashMap<HWND, Layout>> = RefCell::default();
}

pub(crate) fn caption_bounds(window: &Window, area: Option<(WindowControlArea, Bounds<Pixels>)>) {
    let Some(hwnd) = super::hwnd(window) else { return };
    if let Some((area, bounds)) = area {
        let hit = match area {
            WindowControlArea::Drag => HTCAPTION,
            WindowControlArea::Min => HTMINBUTTON,
            WindowControlArea::Max => HTMAXBUTTON,
            WindowControlArea::Close => HTCLOSE,
        };
        let bounds = cordis_view::snap_device_bounds(bounds, window.scale_factor());
        let rect = RECT {
            left: bounds.left().0,
            top: bounds.top().0,
            right: bounds.right().0,
            bottom: bounds.bottom().0,
        };
        LAYOUTS.with_borrow_mut(|layouts| {
            if let Some(layout) = layouts.get_mut(&hwnd) {
                layout.areas.push((hit, rect));
            }
        });
        return;
    }

    if !LAYOUTS.with_borrow(|layouts| layouts.contains_key(&hwnd)) {
        // SAFETY: this window is owned by GPUI on this thread.
        if unsafe { SetWindowSubclass(hwnd, Some(hit_test_proc), 0, 0) } == 0 {
            return;
        }
    }
    let mut client = RECT::default();
    // SAFETY: the live HWND and the output rectangle belong to this thread.
    let dpi = unsafe {
        GetClientRect(hwnd, &mut client);
        GetDpiForWindow(hwnd)
    };
    LAYOUTS.with_borrow_mut(|layouts| {
        let layout = layouts.entry(hwnd).or_default();
        layout.areas.clear();
        layout.size = (client.right, client.bottom);
        layout.dpi = dpi;
    });
}

unsafe extern "system" fn hit_test_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: this forwards messages on a live window's subclass chain.
    unsafe {
        if message == WM_NCDESTROY {
            LAYOUTS.with_borrow_mut(|layouts| layouts.remove(&window));
            RemoveWindowSubclass(window, Some(hit_test_proc), id);
        }
        if message == WM_NCRBUTTONUP
            && wparam == HTCAPTION as WPARAM
            && caption_hit(window, lparam) == Some(HTCAPTION as LRESULT)
        {
            show_system_menu_at(window, screen_point(lparam));
            return 0;
        }
        let hit = DefSubclassProc(window, message, wparam, lparam);
        // Win32 hit-tests the new point before sending its move event. Keep
        // frame hits from GPUI and resolve the title strip from its layout.
        if message == WM_NCHITTEST
            && matches!(hit as u32, HTCLIENT | HTCAPTION | HTMINBUTTON | HTMAXBUTTON | HTCLOSE)
        {
            return caption_hit(window, lparam).unwrap_or(hit);
        }
        hit
    }
}

fn caption_hit(window: HWND, point: LPARAM) -> Option<LRESULT> {
    let mut client = RECT::default();
    let mut point = screen_point(point);
    // SAFETY: the two output buffers are writable. The caller handles this HWND's messages.
    let dpi = unsafe {
        if GetWindowLongPtrW(window, GWL_STYLE) as u32 & WS_SYSMENU == 0
            || GetClientRect(window, &mut client) == 0
            || ScreenToClient(window, &mut point) == 0
            || !contains(client, point)
        {
            return None;
        }
        GetDpiForWindow(window)
    };
    LAYOUTS.with_borrow(|layouts| {
        let layout = layouts.get(&window)?;
        if layout.areas.is_empty()
            || layout.dpi != dpi
            || layout.size != (client.right, client.bottom)
        {
            return None;
        }
        let hit = layout
            .areas
            .iter()
            .find_map(|&(hit, area)| contains(area, point).then_some(hit))
            .unwrap_or(HTCLIENT);
        Some(hit as LRESULT)
    })
}

fn screen_point(point: LPARAM) -> POINT {
    POINT { x: i32::from(point as i16), y: i32::from((point >> 16) as i16) }
}

fn show_system_menu_at(window: HWND, point: POINT) {
    // SAFETY: this runs in the owning window's subclass. Win32 owns the menu.
    unsafe {
        let menu = GetSystemMenu(window, 0);
        if !menu.is_null() {
            // Tracking the popup directly leaves its item states to the owner.
            let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
            let maximized = IsZoomed(window) != 0;
            let minimized = IsIconic(window) != 0;
            for (command, enabled) in [
                (SC_RESTORE, maximized || minimized),
                (SC_MOVE, !maximized),
                (SC_SIZE, !maximized && !minimized && style & WS_THICKFRAME != 0),
                (SC_MINIMIZE, !minimized && style & WS_MINIMIZEBOX != 0),
                (SC_MAXIMIZE, !maximized && style & WS_MAXIMIZEBOX != 0),
            ] {
                let state = if enabled { MF_ENABLED } else { MF_GRAYED };
                EnableMenuItem(menu, command, MF_BYCOMMAND | state);
            }
            let command = TrackPopupMenuEx(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                window,
                std::ptr::null(),
            );
            if command != 0 {
                PostMessageW(window, WM_SYSCOMMAND, command as WPARAM, -1);
            }
        }
    }
}

fn contains(rect: RECT, point: POINT) -> bool {
    (rect.left..rect.right).contains(&point.x) && (rect.top..rect.bottom).contains(&point.y)
}

pub(crate) fn caption_action(window: &Window, area: WindowControlArea) {
    if window.is_fullscreen() {
        return;
    }
    let Some(hwnd) = super::hwnd(window) else { return };
    let command = match area {
        WindowControlArea::Min if window.is_minimizable() => SC_MINIMIZE,
        WindowControlArea::Max if window.is_resizable() => {
            if window.is_maximized() {
                SC_RESTORE
            } else {
                SC_MAXIMIZE
            }
        }
        WindowControlArea::Close => SC_CLOSE,
        _ => return,
    };
    // SAFETY: this queues a system command on the window owned by GPUI. In
    // particular SC_CLOSE delivers WM_CLOSE to the host's close handler.
    unsafe { PostMessageW(hwnd, WM_SYSCOMMAND, command as usize, -1) };
}

pub(crate) fn show_window_menu(window: &Window) {
    if !window.is_fullscreen()
        && let Some(hwnd) = super::hwnd(window)
    {
        queue_system_menu(hwnd);
    }
}

fn queue_system_menu(hwnd: HWND) {
    // SAFETY: the live HWND belongs to the app. A space with SC_KEYMENU opens its system menu.
    unsafe {
        if GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_SYSMENU != 0 {
            PostMessageW(hwnd, WM_SYSCOMMAND, SC_KEYMENU as WPARAM, b' ' as LPARAM);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use cordis_ui::{Group, Page, Row, SettingsEvent};
    use cordis_ui_gpui::{CaptionActions, CaptionHitTest, settings_metrics};
    use gpui::{AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
        IUIAutomationInvokePattern, IUIAutomationRangeValuePattern, IUIAutomationTextPattern,
        TreeScope_Descendants, UIA_ButtonControlTypeId, UIA_DocumentControlTypeId,
        UIA_InvokePatternId, UIA_RangeValuePatternId, UIA_SliderControlTypeId, UIA_TextPatternId,
    };
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EndMenu, GetMenuState, HTTOP, IsWindow, MF_DISABLED, MSGF_MENU, SendMessageW,
        WM_CANCELMODE, WM_ENTERIDLE, WM_MOUSEMOVE, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN,
        WM_NCLBUTTONUP,
    };

    use super::*;

    static INVOKED: AtomicUsize = AtomicUsize::new(0);
    static WINDOW_MENUS: AtomicUsize = AtomicUsize::new(0);

    fn record_caption_action(window: &Window, area: WindowControlArea) {
        INVOKED.fetch_add(1, Ordering::SeqCst);
        caption_action(window, area);
    }

    #[test]
    #[ignore = "requires Windows UI Automation and a GPUI compositor"]
    fn the_accessible_caption_invokes_native_window_actions() {
        // Isolate GPUI's Windows compositor from the other native window fixtures.
        const CHILD: &str = "CORDIS_CAPTION_ACCESSIBILITY_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let name =
                concat!(module_path!(), "::the_accessible_caption_invokes_native_window_actions");
            let (_, name) = name.split_once("::").unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([name, "--exact", "--ignored", "--test-threads=1"])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success(), "caption test process exited with {status}");
            return;
        }

        let result = Rc::new(RefCell::new(None));
        let completed = Rc::clone(&result);
        gpui_platform::application().run(move |cx| {
            cx.set_global(CaptionActions(record_caption_action));
            cx.set_global(CaptionHitTest(caption_bounds));
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(120.0), px(120.0)),
                        size(px(settings_metrics::WINDOWS_MIN_WIDTH), px(settings_metrics::WINDOWS_MIN_HEIGHT)),
                    ))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Cordis caption test".into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    focus: false,
                    ..Default::default()
                },
                move |window, cx| {
                    let hwnd = super::super::hwnd(window).unwrap() as usize;
                    // SAFETY: this test owns the window on the current thread.
                    assert_ne!(unsafe { SetWindowSubclass(hwnd as _, Some(observe_window_menu), 0, 0) }, 0);
                    let closes = Arc::new(AtomicUsize::new(0));
                    let close_guard = Arc::clone(&closes);
                    window.on_window_should_close(cx, move |_, _| {
                        close_guard.fetch_add(1, Ordering::SeqCst);
                        false
                    });
                    let (send, receive) = tokio::sync::oneshot::channel();
                    let opacity = Arc::new(AtomicUsize::new(0));
                    let events = Arc::clone(&opacity);
                    std::thread::spawn(move || {
                        let _ = send.send(probe(HWND(hwnd as _), &closes, &opacity));
                    });
                    window.spawn(cx, async move |cx| {
                        let timeout = cx.background_executor().timer(Duration::from_secs(10));
                        let outcome = tokio::select! {
                            result = receive => result.unwrap_or_else(|_| Err("automation worker stopped".into())),
                            _ = timeout => Err("caption automation timed out".into()),
                        };
                        completed.replace(Some(outcome));
                        let _ = cx.update(|window, _| window.remove_window());
                    }).detach();
                    cx.new(|cx| {
                        let mut settings = crate::settings_window::view(window.appearance(), cx);
                        settings.show(opacity_page(60), cx);
                        cx.subscribe(&cx.entity(), move |settings, _, event, cx| {
                            if let SettingsEvent::SetPercentage(id, value) = event
                                && id == "appearance-opacity"
                            {
                                settings.show(opacity_page(*value), cx);
                                events.store(usize::from(*value), Ordering::SeqCst);
                            }
                        }).detach();
                        settings
                    })
                },
            ).unwrap();
        });
        result.borrow_mut().take().expect("caption test completed").unwrap();
        assert_eq!(INVOKED.load(Ordering::SeqCst), 4);
    }

    unsafe extern "system" fn observe_window_menu(
        window: super::HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        _: usize,
    ) -> LRESULT {
        // SAFETY: only the test-owned window and its menus reach this subclass.
        unsafe {
            if message == WM_ENTERIDLE && wparam == MSGF_MENU as WPARAM {
                let menu = GetSystemMenu(window, 0);
                if !menu.is_null() {
                    let state = |command| GetMenuState(menu, command, MF_BYCOMMAND);
                    let disabled = MF_DISABLED | MF_GRAYED;
                    let restore = state(SC_RESTORE);
                    if state(SC_CLOSE) & disabled == 0
                        && state(SC_MAXIMIZE) & disabled == 0
                        && restore != u32::MAX
                        && restore & disabled != 0
                    {
                        WINDOW_MENUS.fetch_add(1, Ordering::SeqCst);
                    }
                }
                EndMenu();
            } else if message == WM_NCDESTROY {
                RemoveWindowSubclass(window, Some(observe_window_menu), id);
            }
            DefSubclassProc(window, message, wparam, lparam)
        }
    }

    fn opacity_page(value: u8) -> Page {
        Page {
            key: "Appearance".into(),
            title: "An unusually long name in the Settings page title".repeat(4),
            back: true,
            groups: vec![Group {
                header: Some("Window".into()),
                rows: vec![Row::Percentage {
                    id: "appearance-opacity".into(),
                    label: "Background Opacity".into(),
                    value,
                    min: 50,
                    max: 100,
                }],
            }],
            ..Page::default()
        }
    }

    #[test]
    #[ignore = "requires Windows UI Automation and a GPUI compositor"]
    fn the_terminal_exposes_current_output_to_ui_automation() {
        use cordis_core::local_shell::Command;
        use cordis_view::{ChildSurface, TerminalStyle, TerminalView};
        use gpui::Focusable;

        const CHILD: &str = "CORDIS_TERMINAL_ACCESSIBILITY_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let name =
                concat!(module_path!(), "::the_terminal_exposes_current_output_to_ui_automation");
            let (_, name) = name.split_once("::").unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([name, "--exact", "--ignored", "--test-threads=1"])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success(), "terminal automation test exited with {status}");
            return;
        }

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let local = cordis_core::Local::running(Command::new("cmd.exe").arg("/D").arg("/Q"));
        let session = Arc::new(runtime.block_on(local.open()).unwrap());
        let test_session = session.clone();
        let result = Rc::new(RefCell::new(None));
        let completed = result.clone();
        gpui_platform::application().run(move |cx| {
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let frame = Bounds::new(point(px(120.0), px(120.0)), size(px(500.0), px(260.0)));
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(frame)),
                    focus: false,
                    ..Default::default()
                },
                move |window, cx| {
                    let hwnd = super::super::hwnd(window).unwrap() as usize;
                    let (send, receive) = tokio::sync::oneshot::channel();
                    let shell = test_session.clone();
                    std::thread::spawn(move || {
                        let _ = send.send(read_terminal_output(HWND(hwnd as _), &shell));
                    });
                    window.spawn(cx, async move |cx| {
                        let timeout = cx.background_executor().timer(Duration::from_secs(10));
                        let outcome = tokio::select! {
                            result = receive => result.unwrap_or_else(|_| Err("automation worker stopped".into())),
                            _ = timeout => Err("terminal automation timed out".into()),
                        };
                        completed.replace(Some(outcome));
                        let _ = cx.update(|window, _| window.remove_window());
                    }).detach();
                    let surface = ChildSurface::attach(window).unwrap();
                    cx.new(|cx| {
                        let mut view =
                            TerminalView::new(test_session, surface, TerminalStyle::default(), cx);
                        view.set_accessible_name(Some("Build terminal".into()), cx);
                        window.focus(&view.focus_handle(cx), cx);
                        view
                    })
                },
            )
            .unwrap();
        });
        session.close_in_place();
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                while session.changed().await {}
            })
            .await
            .unwrap();
        });
        result.borrow_mut().take().expect("terminal test completed").unwrap();
    }

    fn read_terminal_output(
        window: HWND,
        session: &cordis_core::TerminalSession,
    ) -> Result<(), String> {
        use cordis_core::terminal::{Input, Key};

        with_automation(window, |root, condition| {
            let node = find_control(
                root,
                condition,
                &format!("terminal-{}", session.id()),
                "Build terminal",
            )?;
            // SAFETY: the element belongs to the test-owned window.
            unsafe {
                if !node.CurrentControlType().is_ok_and(|role| role == UIA_DocumentControlTypeId) {
                    return Err("the terminal does not expose a document role".into());
                }
                let pattern: IUIAutomationTextPattern =
                    node.GetCurrentPatternAs(UIA_TextPatternId).map_err(|error| {
                        format!("terminal has no UI Automation Text pattern: {error}")
                    })?;
                session
                    .send(&Input::Paste("echo cordis^_uia^_output".into()))
                    .map_err(|e| e.to_string())?;
                session.send(&Input::key(Key::Enter)).map_err(|e| e.to_string())?;
                wait_for("the new terminal output in the Text pattern", || {
                    pattern.DocumentRange().and_then(|range| range.GetText(-1)).is_ok_and(|text| {
                        text.to_string().lines().any(|line| line.trim() == "cordis_uia_output")
                    })
                })
            }
        })
    }

    fn with_automation(
        window: HWND,
        action: impl FnOnce(&IUIAutomationElement, &IUIAutomationCondition) -> Result<(), String>,
    ) -> Result<(), String> {
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                // SAFETY: balances the worker's successful CoInitializeEx.
                unsafe { CoUninitialize() };
            }
        }

        // SAFETY: COM and UI Automation live on the worker, separate from the
        // GUI thread. All queried elements belong to the test-owned window.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().map_err(|error| error.to_string())?;
            let _apartment = Apartment;
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                    .map_err(|error| error.to_string())?;
            let root = automation.ElementFromHandle(window).map_err(|error| error.to_string())?;
            let condition = automation.CreateTrueCondition().map_err(|error| error.to_string())?;
            action(&root, &condition)
        }
    }

    fn probe(window: HWND, closes: &AtomicUsize, opacity: &AtomicUsize) -> Result<(), String> {
        with_automation(window, |root, condition| {
            verify_hit_targets(window, root, condition)?;
            set_opacity(root, condition, opacity)?;
            invoke(root, condition, "caption-zoom", "Maximize")?;
            wait_for("the window to maximize", || unsafe { IsZoomed(window.0) != 0 })?;
            invoke(root, condition, "caption-zoom", "Restore")?;
            wait_for("the window to restore", || unsafe { IsZoomed(window.0) == 0 })?;
            invoke(root, condition, "caption-close", "Close")?;
            wait_for("the close handler to run", || closes.load(Ordering::SeqCst) == 1)?;
            if unsafe { IsWindow(window.0) } == 0 {
                return Err("the application declined Close but the window disappeared".into());
            }
            invoke(root, condition, "caption-minimize", "Minimize")?;
            wait_for("the window to minimize", || unsafe { IsIconic(window.0) != 0 })
        })
    }

    fn verify_hit_targets(
        window: HWND,
        root: &IUIAutomationElement,
        condition: &IUIAutomationCondition,
    ) -> Result<(), String> {
        let back = find_control(root, condition, "settings-back", "Back")?;
        let maximize = find_control(root, condition, "caption-zoom", "Maximize")?;
        let minimize = find_control(root, condition, "caption-minimize", "Minimize")?;
        let close = find_control(root, condition, "caption-close", "Close")?;
        // SAFETY: the automation elements are in the test window.
        let bounds = |element: IUIAutomationElement| unsafe {
            element.CurrentBoundingRectangle().map_err(|error| error.to_string())
        };
        let (back, maximize, minimize, close) =
            (bounds(back)?, bounds(maximize)?, bounds(minimize)?, bounds(close)?);
        let screen = [
            ("Back", (back.left + back.right) / 2, (back.top + back.bottom) / 2, HTCLIENT),
            (
                "page title",
                (back.right + maximize.left) / 2,
                (back.top + back.bottom) / 2,
                HTCAPTION,
            ),
            (
                "Maximize",
                (maximize.left + maximize.right) / 2,
                (maximize.top + maximize.bottom) / 2,
                HTMAXBUTTON,
            ),
            (
                "Minimize",
                (minimize.left + minimize.right) / 2,
                (minimize.top + minimize.bottom) / 2,
                HTMINBUTTON,
            ),
            ("Close", (close.left + close.right) / 2, (close.top + close.bottom) / 2, HTCLOSE),
        ];
        let pack = |x: i32, y: i32| (u32::from(x as u16) | (u32::from(y as u16) << 16)) as isize;
        for &(_, stale_x, stale_y, _) in &[screen[0], screen[2]] {
            let mut client = POINT { x: stale_x, y: stale_y };
            // SAFETY: only the test-owned window receives these messages and the point is writable.
            unsafe {
                if ScreenToClient(window.0, &mut client) == 0 {
                    return Err("could not convert the caption test point".into());
                }
                SendMessageW(window.0, WM_MOUSEMOVE, 0, pack(client.x, client.y));
            }
            // Win32 sends WM_NCHITTEST before the move message at the new point.
            for (area, x, y, expected) in screen {
                let result = unsafe { SendMessageW(window.0, WM_NCHITTEST, 0, pack(x, y)) };
                if result != expected as isize {
                    return Err(format!("{area} hit test returned {result}, expected {expected}"));
                }
            }
        }
        let (_, x, y, _) = screen[1];
        // SAFETY: these queries and messages are limited to the test-owned window.
        unsafe {
            let mut client = RECT::default();
            if GetClientRect(window.0, &mut client) == 0 {
                return Err("could not read the caption test window bounds".into());
            }
            let mut top_edge = POINT { x: client.right / 2, y: 1 };
            if ClientToScreen(window.0, &mut top_edge) == 0 {
                return Err("could not convert the caption resize point".into());
            }
            let resize = SendMessageW(window.0, WM_NCHITTEST, 0, pack(top_edge.x, top_edge.y));
            if resize != HTTOP as isize {
                return Err(format!("top frame hit test returned {resize}, expected {HTTOP}"));
            }
            let (_, button_x, button_y, _) = screen[2];
            let button_point = pack(button_x, button_y);
            SendMessageW(window.0, WM_NCLBUTTONDOWN, HTMAXBUTTON as usize, button_point);
            SendMessageW(window.0, WM_NCLBUTTONUP, HTMAXBUTTON as usize, button_point);
            wait_for("the maximize button press to maximize", || IsZoomed(window.0) != 0)?;
            PostMessageW(window.0, WM_SYSCOMMAND, SC_RESTORE as usize, -1);
            wait_for("the window to restore after the button press", || IsZoomed(window.0) == 0)?;

            SendMessageW(window.0, WM_NCLBUTTONDBLCLK, HTCAPTION as usize, pack(x, y));
            wait_for("the title double-click to maximize", || IsZoomed(window.0) != 0)?;
            PostMessageW(window.0, WM_SYSCOMMAND, SC_RESTORE as usize, -1);
            wait_for("the window to restore after the title hit test", || IsZoomed(window.0) == 0)?;

            PostMessageW(window.0, WM_NCRBUTTONUP, HTCAPTION as WPARAM, pack(x, y));
            let right_click = wait_for("right-click to open the system menu", || {
                WINDOW_MENUS.load(Ordering::SeqCst) == 1
            });
            PostMessageW(window.0, WM_CANCELMODE, 0, 0);
            right_click?;

            queue_system_menu(window.0);
            let keyboard = wait_for("the keyboard command to open the system menu", || {
                WINDOW_MENUS.load(Ordering::SeqCst) == 2
            });
            PostMessageW(window.0, WM_CANCELMODE, 0, 0);
            keyboard
        }
    }

    fn invoke(
        root: &IUIAutomationElement,
        condition: &IUIAutomationCondition,
        id: &str,
        name: &str,
    ) -> Result<(), String> {
        let button = find_control(root, condition, id, name)?;
        // SAFETY: the element belongs to the test window and is a named button.
        unsafe {
            if !button.CurrentControlType().is_ok_and(|role| role == UIA_ButtonControlTypeId) {
                return Err(format!("{id} doesn't expose the {name} button role"));
            }
            let pattern: IUIAutomationInvokePattern = button
                .GetCurrentPatternAs(UIA_InvokePatternId)
                .map_err(|error| format!("{name} has no Invoke pattern: {error}"))?;
            pattern.Invoke().map_err(|error| format!("invoking {name}: {error}"))
        }
    }

    fn set_opacity(
        root: &IUIAutomationElement,
        condition: &IUIAutomationCondition,
        opacity: &AtomicUsize,
    ) -> Result<(), String> {
        let slider =
            find_control(root, condition, "slider-appearance-opacity", "Background Opacity")?;
        // SAFETY: the slider and its interfaces belong to the test-owned window.
        unsafe {
            if !slider.CurrentControlType().is_ok_and(|role| role == UIA_SliderControlTypeId) {
                return Err("Background Opacity doesn't expose the slider role".into());
            }
            let range: IUIAutomationRangeValuePattern =
                slider.GetCurrentPatternAs(UIA_RangeValuePatternId).map_err(|error| {
                    format!("Background Opacity has no RangeValue pattern: {error}")
                })?;
            let values = (
                range.CurrentMinimum().ok(),
                range.CurrentMaximum().ok(),
                range.CurrentSmallChange().ok(),
                range.CurrentValue().ok(),
            );
            if values != (Some(50.0), Some(100.0), Some(1.0), Some(60.0)) {
                return Err(format!("unexpected opacity range {values:?}"));
            }
            range.SetValue(71.0).map_err(|error| error.to_string())?;
            wait_for("the settings event and updated slider value", || {
                opacity.load(Ordering::SeqCst) == 71 && range.CurrentValue().ok() == Some(71.0)
            })
        }
    }

    fn find_control(
        root: &IUIAutomationElement,
        condition: &IUIAutomationCondition,
        id: &str,
        name: &str,
    ) -> Result<IUIAutomationElement, String> {
        let mut control = None;
        wait_for(name, || {
            // SAFETY: the initialized worker owns these automation interfaces.
            unsafe {
                control =
                    root.FindAll(TreeScope_Descendants, condition).ok().and_then(|elements| {
                        (0..elements.Length().ok()?)
                            .filter_map(|index| elements.GetElement(index).ok())
                            .find(|element| {
                                element.CurrentAutomationId().is_ok_and(|found| found == id)
                                    && element.CurrentName().is_ok_and(|label| label == name)
                            })
                    });
            }
            control.is_some()
        })?;
        control.ok_or_else(|| format!("{name} is unavailable"))
    }

    fn wait_for(description: &str, mut check: impl FnMut() -> bool) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !check() {
            if Instant::now() >= deadline {
                return Err(format!("timed out waiting for {description}"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }
}
