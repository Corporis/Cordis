//! Show the same workspace as a drop-down on the pointer's monitor.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use cordis_desktop_core::keys::KeyBinding;
use cordis_desktop_core::quick::{self, CloseWindow, Frame, Preferences};
use gpui::{App, AsyncWindowContext, Window};
use tokio::sync::mpsc::{self, UnboundedSender};
use windows::Win32::UI::Shell::ITaskbarList3;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MonitorFromPoint, MonitorFromRect,
    MonitorFromWindow,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
    VkKeyScanW,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::super::{CloseDecision, Command, push_command};
use super::placement::monitor_work_area;
use super::{hwnd, instance, taskbar, tray, wide};

pub(super) const TRAY: u32 = WM_APP + 0x137;
const HOTKEY_FIRST: i32 = 0x1240;

enum Action {
    TrayMenu(POINT),
    Toggle { point: POINT, foreground: HWND },
    Reveal,
    Relaunch(Option<Command>),
    Close,
    Apply,
    Question,
    Reset,
    AutoHide,
    Fullscreen,
    ResumeFullscreen,
    Refit,
    TaskbarButtonCreated,
}

struct Home {
    placement: Placement,
    visible: bool,
    previous: HWND,
    fullscreen: bool,
}

#[derive(Clone, Copy)]
struct Placement {
    native: WINDOWPLACEMENT,
    /// Windows Snap can show a different rectangle from rcNormalPosition.
    visible_frame: Option<VisibleFrame>,
}

#[derive(Clone, Copy)]
struct VisibleFrame {
    bounds: RECT,
    work_area: RECT,
}

impl VisibleFrame {
    fn work_area(bounds: &RECT) -> Option<RECT> {
        // SAFETY: the screen rectangle is readable for the monitor query.
        monitor_work_area(unsafe { MonitorFromRect(bounds, MONITOR_DEFAULTTONULL) })
    }

    fn capture(window: HWND) -> Option<Self> {
        let bounds = window_frame(window)?;
        Some(Self { bounds, work_area: Self::work_area(&bounds)? })
    }

    fn restore(self, window: HWND) -> bool {
        // Leave the native placement in effect if the monitor was removed or
        // its work area changed while Quick Terminal was open.
        if Self::work_area(&self.bounds).map(rect_edges) != Some(rect_edges(self.work_area))
            || window_frame(window).map(rect_edges) == Some(rect_edges(self.bounds))
        {
            return true;
        }
        place_frame(window, self.bounds, HWND_TOP, SWP_NOACTIVATE | SWP_NOZORDER)
    }
}

struct State {
    window: HWND,
    actions: UnboundedSender<Action>,
    home: Option<Home>,
    /// Applying a frame can deliver WM_DPICHANGED before SetWindowPos returns.
    applying_frame: Option<RECT>,
    drag_size: Option<(f64, f64)>,
    refit_pending: bool,
    hidden: bool,
    /// SetWindowPlacement with SW_HIDE preserves the frame but loses the show state.
    hidden_placement: Option<Placement>,
    /// Fullscreen can replace the normal rectangle, particularly while minimized.
    fullscreen_placement: Option<Placement>,
    resume_fullscreen: bool,
    taskbar_created: u32,
    taskbar_button_created: u32,
    taskbar: Option<ITaskbarList3>,
    taskbar_progress: taskbar::Status,
    relaunch_property: Option<Vec<u16>>,
    _appearance_watch: Option<super::preferences::AppearanceWatch>,
    tray: bool,
    bindings: [Option<KeyBinding>; 2],
    registered: [bool; 2],
    refused: [bool; 2],
    hotkeys_enabled: bool,
}

impl State {
    fn new(window: HWND, taskbar_created: u32, actions: UnboundedSender<Action>) -> Self {
        let appearance_watch = super::preferences::AppearanceWatch::start(|| {
            push_command(Command::AppearanceChanged);
        });
        // SAFETY: the name is NUL terminated and lives through registration.
        let taskbar_button_created =
            unsafe { RegisterWindowMessageW(wide("TaskbarButtonCreated").as_ptr()) };
        Self {
            window,
            actions,
            home: None,
            applying_frame: None,
            drag_size: None,
            refit_pending: false,
            hidden: false,
            hidden_placement: None,
            fullscreen_placement: None,
            resume_fullscreen: false,
            taskbar_created,
            taskbar_button_created,
            taskbar: None,
            taskbar_progress: taskbar::Status::Idle,
            relaunch_property: None,
            _appearance_watch: appearance_watch,
            tray: false,
            bindings: Default::default(),
            registered: [false; 2],
            refused: [false; 2],
            hotkeys_enabled: false,
        }
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn state<T>(read: impl FnOnce(&State) -> T) -> Option<T> {
    STATE.with_borrow(|slot| slot.as_ref().map(read))
}

fn display_changed() {
    let schedule = STATE.with_borrow_mut(|slot| {
        let Some(quick) = slot.as_mut().filter(|quick| quick.home.is_some()) else {
            return false;
        };
        quick.refit_pending = true;
        quick.drag_size.is_none()
    });
    if schedule {
        enqueue(Action::Refit);
    }
}

fn retry_refit() {
    if state(|quick| quick.refit_pending) == Some(true) {
        enqueue(Action::Refit);
    }
}

pub fn attach(window: &Window, cx: &App) {
    let Some(handle) = hwnd(window) else { return };
    let (actions, mut pending) = mpsc::unbounded_channel();
    // SAFETY: GPUI's HWND belongs to the calling thread. Messages are
    // delivered on that thread and the subclass is removed with the window.
    unsafe {
        if SetWindowSubclass(handle, Some(window_proc), 0, 0) == 0 {
            return;
        }
        let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        let state = State::new(handle, taskbar_created, actions);
        STATE.with_borrow_mut(|slot| *slot = Some(state));
    }
    match instance::publish(handle) {
        Ok(property) => STATE.with_borrow_mut(|slot| {
            if let Some(quick) = slot.as_mut() {
                quick.relaunch_property = Some(property);
            }
        }),
        Err(error) => eprintln!("cordis-desktop: publish the Windows workspace: {error}"),
    }
    push_command(Command::AppearanceChanged);
    // Fullscreen changes are asynchronous in GPUI. Process the native requests
    // in order and keep Win32 placement outside of GPUI's window update.
    window
        .spawn(cx, async move |cx| {
            while let Some(action) = pending.recv().await {
                if state(|state| state.window) != Some(handle) {
                    break;
                }
                perform(handle, action, Preferences::load(), cx).await;
            }
        })
        .detach();
    apply_preferences();
}

pub(crate) fn show_taskbar_progress(all: impl Iterator<Item = cordis_core::terminal::Progress>) {
    let progress = taskbar::Status::from_terminals(all);
    let target = STATE.with_borrow_mut(|slot| {
        let quick = slot.as_mut()?;
        if quick.taskbar_progress == progress {
            return None;
        }
        quick.taskbar_progress = progress;
        Some((quick.window, quick.taskbar.clone()?))
    });
    if let Some((window, taskbar)) = target.filter(|(window, _)| visible(*window)) {
        let _ = progress.apply(&taskbar, window);
    }
}

fn restore_taskbar_progress(window: HWND) -> windows::core::Result<()> {
    if !visible(window) {
        return Ok(());
    }
    let taskbar = taskbar::connect()?;
    let update = STATE.with_borrow_mut(|slot| {
        let quick = slot.as_mut().filter(|quick| quick.window == window)?;
        Some((quick.taskbar_progress, quick.taskbar.replace(taskbar.clone())))
    });
    if let Some((progress, _previous)) = update {
        progress.apply(&taskbar, window)?;
    }
    Ok(())
}

pub fn toggle() {
    let mut point = POINT::default();
    // SAFETY: GetCursorPos fills the writable point.
    if unsafe { GetCursorPos(&mut point) } != 0 {
        enqueue(Action::Toggle { point, foreground: foreground() });
    }
}

pub fn reveal() {
    enqueue(Action::Reveal);
}

pub fn apply_preferences() {
    enqueue(Action::Apply);
}

pub fn reset_size() {
    enqueue(Action::Reset);
}

pub fn present_for_question() {
    enqueue(Action::Question);
}

pub fn hide_for_close() {
    enqueue(Action::Close);
}

pub(crate) fn toggle_workspace_fullscreen() -> bool {
    enqueue(Action::Fullscreen)
}

pub fn close_decision() -> CloseDecision {
    if state(|_| ()).is_none() {
        return CloseDecision::Allow;
    }
    if is_summoned() || Preferences::load().close == CloseWindow::Hide {
        CloseDecision::Hide
    } else {
        CloseDecision::Quit
    }
}

pub fn is_summoned() -> bool {
    state(|state| state.home.is_some()).unwrap_or(false)
}

fn enqueue(action: Action) -> bool {
    state(|state| state.actions.send(action).is_ok()).unwrap_or(false)
}

pub fn shortcuts(bindings: [Option<KeyBinding>; 2]) -> [bool; 2] {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot.as_mut() else { return bindings.map(|slot| slot.is_some()) };
        let enabled = Preferences::load().enabled;
        if state.bindings == bindings && state.hotkeys_enabled == enabled {
            return state.refused;
        }
        unregister(state.window, state.registered);
        state.bindings = bindings;
        state.hotkeys_enabled = enabled;
        state.registered = [false; 2];
        state.refused = [false; 2];
        if enabled {
            for (index, binding) in state.bindings.iter().enumerate() {
                let Some(binding) = binding else { continue };
                state.registered[index] = hotkey(binding).is_some_and(|(key, modifiers)| {
                    // SAFETY: registration belongs to this thread's workspace HWND.
                    unsafe {
                        RegisterHotKey(state.window, HOTKEY_FIRST + index as i32, modifiers, key)
                            != 0
                    }
                });
                state.refused[index] = !state.registered[index];
            }
        }
        state.refused
    })
}

fn unregister(window: HWND, registered: [bool; 2]) {
    for (index, registered) in registered.into_iter().enumerate() {
        if registered {
            // SAFETY: balances RegisterHotKey on the same thread.
            unsafe { UnregisterHotKey(window, HOTKEY_FIRST + index as i32) };
        }
    }
}

pub fn hotkey(binding: &KeyBinding) -> Option<(u32, u32)> {
    let mut modifiers = MOD_NOREPEAT;
    for (from, to) in [
        (KeyBinding::CONTROL, MOD_CONTROL),
        (KeyBinding::ALT, MOD_ALT),
        (KeyBinding::SHIFT, MOD_SHIFT),
        (KeyBinding::COMMAND, MOD_WIN),
    ] {
        if binding.modifiers & from != 0 {
            modifiers |= to;
        }
    }
    let key = match binding.key.as_str() {
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "enter" => 0x0d,
        "tab" => 0x09,
        "space" => 0x20,
        "escape" => 0x1b,
        "backspace" => 0x08,
        "delete" => 0x2e,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        key if key.len() > 1 && key.starts_with('f') => {
            let number: u32 = key[1..].parse().ok()?;
            if !(1..=20).contains(&number) {
                return None;
            }
            0x70 + number - 1
        }
        key => {
            let key = if key == "plus" { "+" } else { key };
            let mut units = key.encode_utf16();
            let first = units.next()?;
            if units.next().is_some() {
                return None;
            }
            // SAFETY: maps a single UTF-16 unit using the calling thread's layout.
            let code = u16::try_from(unsafe { VkKeyScanW(first) }).ok()?;
            let shift = code >> 8;
            // Dead keys and AltGr combinations are not global shortcuts.
            if shift & !1 != 0 {
                return None;
            }
            if shift != 0 {
                modifiers |= MOD_SHIFT;
            }
            u32::from(code & 0xff)
        }
    };
    Some((key, modifiers))
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    match message {
        WM_COPYDATA if state(|quick| quick.window) == Some(window) => {
            // SAFETY: this is a synchronous WM_COPYDATA to the workspace.
            if let Some(request) = unsafe { instance::request(lparam) } {
                return isize::from(enqueue(Action::Relaunch(request)));
            }
        }
        WM_HOTKEY if (HOTKEY_FIRST as usize..HOTKEY_FIRST as usize + 2).contains(&wparam) => {
            toggle();
            return 0;
        }
        TRAY => {
            match lparam as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => reveal(),
                WM_RBUTTONUP => {
                    let mut position = POINT::default();
                    // SAFETY: the tray callback supplies no coordinates; GetCursorPos fills the local point.
                    if unsafe { GetCursorPos(&mut position) } != 0 {
                        enqueue(Action::TrayMenu(position));
                    }
                }
                _ => {}
            }
            return 0;
        }
        WM_ACTIVATE => {
            if wparam as u16 == WA_INACTIVE as u16 {
                if is_summoned() && outside(lparam as HWND) {
                    enqueue(Action::AutoHide);
                }
            } else if wparam >> 16 == 0 {
                if state(|state| state.resume_fullscreen) == Some(true) {
                    enqueue(Action::ResumeFullscreen);
                }
                retry_refit();
            }
        }
        WM_DPICHANGED => {
            if let Some(mut frame) = state(|state| state.applying_frame).flatten() {
                // GPUI needs the DPI message to update its scale and surface.
                // Give it the frame selected for the destination monitor.
                // SAFETY: the replacement RECT lives through this synchronous call.
                return unsafe {
                    DefSubclassProc(window, message, wparam, (&mut frame as *mut RECT) as LPARAM)
                };
            }
            if state(|state| state.drag_size.is_none()) == Some(true) {
                display_changed();
            }
        }
        WM_ENTERSIZEMOVE if is_summoned() => {
            let size = window_size(window);
            STATE.with_borrow_mut(|slot| {
                if let Some(state) = slot.as_mut() {
                    state.drag_size = size;
                }
            });
        }
        WM_EXITSIZEMOVE if is_summoned() => {
            store_size(window);
            retry_refit();
        }
        WM_DISPLAYCHANGE => display_changed(),
        WM_SHOWWINDOW if wparam == 0 => {
            let _taskbar =
                STATE.with_borrow_mut(|slot| slot.as_mut().and_then(|quick| quick.taskbar.take()));
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
            if message == WM_SETTINGCHANGE && wparam == SPI_SETWORKAREA as WPARAM {
                display_changed();
            }
            push_command(Command::AppearanceChanged);
        }
        WM_GETMINMAXINFO if lparam != 0 && is_summoned() => {
            // SAFETY: Win32 provides writable MINMAXINFO during this message.
            unsafe {
                let result = DefSubclassProc(window, message, wparam, lparam);
                let info = &mut *(lparam as *mut MINMAXINFO);
                info.ptMinTrackSize.y = (quick::MIN_HEIGHT * scale(window)).round() as i32;
                if let Some(frame) = state(|state| state.applying_frame).flatten() {
                    info.ptMinTrackSize.x = info.ptMinTrackSize.x.min(frame.right - frame.left);
                    info.ptMinTrackSize.y = info.ptMinTrackSize.y.min(frame.bottom - frame.top);
                }
                return result;
            }
        }
        WM_NCDESTROY => {
            let state = STATE.with_borrow_mut(Option::take);
            if let Some(state) = state {
                if let Some(property) = state.relaunch_property {
                    instance::unpublish(window, &property);
                }
                unregister(window, state.registered);
                if state.tray {
                    tray::set(window, false);
                }
            }
            // SAFETY: remove the callback before passing on destruction.
            unsafe { RemoveWindowSubclass(window, Some(window_proc), 0) };
        }
        message if message != 0 && state(|state| state.taskbar_created) == Some(message) => {
            STATE.with_borrow_mut(|slot| {
                if let Some(state) = slot.as_mut() {
                    state.tray = false;
                }
            });
            refresh_tray(window, &Preferences::load());
        }
        message if message != 0 && state(|state| state.taskbar_button_created) == Some(message) => {
            // Invoke COM after returning to Explorer, which may have sent
            // this message synchronously.
            enqueue(Action::TaskbarButtonCreated);
        }
        _ => {}
    }
    // SAFETY: original message arguments are passed unchanged.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

async fn perform(window: HWND, action: Action, prefs: Preferences, cx: &mut AsyncWindowContext) {
    let fullscreen = match action {
        Action::Toggle { foreground, .. }
            if is_summoned()
                && (!prefs.enabled
                    || foreground == window && visible(window) && !minimized(window)) =>
        {
            restore(window, false, &prefs)
        }
        Action::Toggle { point, foreground } => summon(window, point, foreground, &prefs, cx).await,
        Action::TrayMenu(position) => {
            // SAFETY: both calls query the monitor containing the cursor; the DPI output buffers are local.
            let (monitor, dpi) = unsafe {
                let monitor = MonitorFromPoint(position, MONITOR_DEFAULTTONEAREST);
                let (mut x, mut y) = (96, 96);
                if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) < 0 || x == 0 {
                    x = 96;
                }
                (monitor, x as f32 / 96.)
            };
            let at =
                gpui::point(gpui::px(position.x as f32 / dpi), gpui::px(position.y as f32 / dpi));
            if let Ok(reply) =
                cx.update(|_, cx| tray::menu(at, gpui::DisplayId::new(monitor as u64), cx))
            {
                match reply.await {
                    Ok(0) => reveal(),
                    Ok(1) => push_command(Command::Quit),
                    _ => {}
                }
            }
            false
        }
        Action::Reveal => show_main(window, &prefs),
        Action::Relaunch(request) => {
            let fullscreen = show_main(window, &prefs);
            if let Some(request) = request {
                push_command(request);
            }
            fullscreen
        }
        Action::Close if is_summoned() => restore(window, false, &prefs),
        Action::Close => {
            close(window, &prefs);
            false
        }
        Action::Apply => apply(window, &prefs),
        Action::Question if is_summoned() || !visible(window) || minimized(window) => {
            show_main(window, &prefs)
        }
        Action::AutoHide if is_summoned() && prefs.auto_hide && outside(foreground()) => {
            restore(window, false, &prefs)
        }
        Action::Reset => {
            reset(window, prefs);
            false
        }
        Action::Fullscreen if is_summoned() => {
            restore(window, true, &prefs);
            true
        }
        Action::Fullscreen => {
            if let Ok(current) = cx.update(|window, _| window.is_fullscreen()) {
                set_fullscreen(window, cx, !current).await;
            }
            false
        }
        Action::ResumeFullscreen => resume_fullscreen(window),
        Action::Refit => {
            refit_overlay(window, &prefs);
            false
        }
        Action::TaskbarButtonCreated => {
            let _ = restore_taskbar_progress(window);
            false
        }
        Action::Question | Action::AutoHide => false,
    };
    if fullscreen {
        set_fullscreen(window, cx, true).await;
    }
}

/// GPUI updates its fullscreen state in a foreground task. Wait for that
/// task before moving the window, or before answering another request.
async fn set_fullscreen(window: HWND, cx: &mut AsyncWindowContext, fullscreen: bool) -> bool {
    let Ok(current) = cx.update(|window, _| window.is_fullscreen()) else { return false };
    if current == fullscreen {
        return true;
    }
    let before = placement(window);
    let was_visible = visible(window);
    let was_minimized = minimized(window);
    if fullscreen {
        STATE.with_borrow_mut(|slot| {
            if let Some(state) = slot.as_mut() {
                state.fullscreen_placement = before;
            }
        });
    }
    if !was_visible {
        // GPUI only toggles a visible HWND. A minimized window satisfies
        // that check without flashing the fullscreen window on screen.
        // SAFETY: this changes only the live workspace window.
        unsafe { ShowWindow(window, SW_SHOWMINNOACTIVE) };
    }
    if cx.update(|window, _| window.toggle_fullscreen()).is_err() {
        return false;
    }
    let start = Instant::now();
    let completed = loop {
        cx.background_executor().timer(Duration::from_millis(16)).await;
        match cx.update(|window, _| window.is_fullscreen()) {
            Ok(current) if current == fullscreen => break true,
            Err(_) => return false,
            _ if quick::exit_stalled(true, start.elapsed()) => {
                eprintln!("cordis-desktop: the fullscreen transition did not finish");
                break false;
            }
            _ => {}
        }
    };
    if completed && !fullscreen {
        let saved = STATE.with_borrow_mut(|slot| {
            slot.as_mut().and_then(|state| state.fullscreen_placement.take())
        });
        if let Some(mut saved) = saved {
            if was_minimized {
                if saved.native.showCmd as i32 == SW_SHOWMAXIMIZED {
                    saved.native.flags |= WPF_RESTORETOMAXIMIZED;
                }
                saved.native.showCmd = SW_SHOWMINIMIZED as u32;
                saved.visible_frame = None;
            }
            if !was_visible {
                STATE.with_borrow_mut(|slot| {
                    if let Some(state) = slot.as_mut() {
                        state.hidden_placement = Some(saved);
                    }
                });
            }
            apply_placement(window, saved, was_visible, false);
            return true;
        }
    }
    if !was_visible {
        // SAFETY: undo the temporary show of the live workspace window.
        unsafe { ShowWindow(window, SW_HIDE) };
    }
    completed
}

fn apply(window: HWND, prefs: &Preferences) -> bool {
    let bindings = state(|state| state.bindings.clone()).unwrap_or_default();
    shortcuts(bindings);
    let fullscreen = !prefs.enabled && is_summoned() && restore(window, false, prefs);
    set_level(window, is_summoned() || prefs.always_on_top);
    refresh_tray(window, prefs);
    fullscreen
}

fn refresh_tray(window: HWND, prefs: &Preferences) -> bool {
    let Some((tray, hidden)) = state(|state| (state.tray, state.hidden)) else { return false };
    let wanted = quick::wants_menu_bar(prefs.enabled, prefs.menu_bar, hidden, true);
    let installed = if wanted == tray {
        tray
    } else {
        let changed = tray::set(window, wanted);
        if changed { wanted } else { tray }
    };
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot.as_mut() {
            state.tray = installed;
        }
    });
    installed
}

fn hidden(value: bool) {
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot.as_mut() {
            state.hidden = value;
        }
    });
}

fn close(window: HWND, prefs: &Preferences) {
    hidden(true);
    let in_tray = refresh_tray(window, prefs);
    if in_tray && visible(window) {
        let saved = placement(window);
        STATE.with_borrow_mut(|slot| {
            if let Some(state) = slot.as_mut() {
                state.hidden_placement = saved;
            }
        });
    } else if !in_tray {
        hidden(false);
    }
    // SAFETY: the workspace still exists when handling its posted action.
    unsafe { ShowWindow(window, if in_tray { SW_HIDE } else { SW_MINIMIZE }) };
}

fn show_main(window: HWND, prefs: &Preferences) -> bool {
    if is_summoned() {
        return restore(window, true, prefs);
    }
    hidden(false);
    let placement =
        STATE.with_borrow_mut(|slot| slot.as_mut().and_then(|state| state.hidden_placement.take()));
    if let Some(placement) = placement {
        apply_placement(window, placement, true, true);
    }
    // SAFETY: restore a minimized window; preserve maximization otherwise.
    unsafe {
        ShowWindow(window, if minimized(window) { SW_RESTORE } else { SW_SHOW });
        SetForegroundWindow(window);
    }
    refresh_tray(window, prefs);
    resume_fullscreen(window)
}

fn resume_fullscreen(window: HWND) -> bool {
    if is_summoned() || !visible(window) || minimized(window) {
        return false;
    }
    STATE.with_borrow_mut(|slot| {
        slot.as_mut().is_some_and(|state| std::mem::take(&mut state.resume_fullscreen))
    })
}

/// Returns whether the request needs to bring the ordinary fullscreen back.
async fn summon(
    window: HWND,
    point: POINT,
    previous: HWND,
    prefs: &Preferences,
    cx: &mut AsyncWindowContext,
) -> bool {
    if !prefs.enabled {
        return false;
    }
    let summoned = is_summoned();
    let was_visible = visible(window);
    let was_fullscreen = if summoned {
        false
    } else {
        let Ok(fullscreen) = cx.update(|window, _| window.is_fullscreen()) else { return false };
        if fullscreen && !set_fullscreen(window, cx, false).await {
            return false;
        }
        fullscreen
    };
    if state(|state| state.window) != Some(window) {
        return false;
    }
    // Resolve the display after leaving fullscreen, which can run across a topology change.
    // SAFETY: MonitorFromPoint reads the saved cursor position by value.
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    let Some(frame) = overlay(window, monitor, prefs) else { return was_fullscreen };
    if !summoned {
        // Only read the ordinary placement after GPUI has left fullscreen.
        let saved =
            if was_visible { None } else { state(|state| state.hidden_placement).flatten() };
        let Some(placement) = saved.or_else(|| placement(window)) else { return was_fullscreen };
        STATE.with_borrow_mut(|slot| {
            if let Some(state) = slot.as_mut() {
                let resume = std::mem::take(&mut state.resume_fullscreen);
                state.home = Some(Home {
                    placement,
                    visible: was_visible,
                    previous,
                    fullscreen: was_fullscreen || resume,
                });
            }
        });
    }
    // SAFETY: normalize maximized/minimized windows before changing the frame.
    unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
    if !place_overlay(window, frame) {
        return restore(window, false, prefs);
    }
    if summoned && !previous.is_null() && previous != window {
        // A recall keeps the ordinary frame and returns focus to the app
        // that was active just before this summon.
        STATE.with_borrow_mut(|slot| {
            if let Some(home) = slot.as_mut().and_then(|state| state.home.as_mut()) {
                home.previous = previous;
            }
        });
    }
    // SAFETY: a registered hotkey is a user-initiated activation.
    unsafe { SetForegroundWindow(window) };
    false
}

fn reset(window: HWND, mut prefs: Preferences) {
    prefs.width = None;
    prefs.height = None;
    save(&prefs);
    if is_summoned() {
        // Settings can be on another monitor, with the pointer in that window.
        fit_current_overlay(window, &prefs);
    }
}

fn refit_overlay(window: HWND, prefs: &Preferences) {
    if !visible(window) || minimized(window) {
        return;
    }
    let ready = STATE.with_borrow_mut(|slot| {
        slot.as_mut().is_some_and(|quick| {
            quick.home.is_some()
                && quick.drag_size.is_none()
                && std::mem::take(&mut quick.refit_pending)
        })
    });
    if ready && !fit_current_overlay(window, prefs) {
        // A monitor can disappear between the two native queries. The next
        // display or activation message can retry once the work area is back.
        STATE.with_borrow_mut(|slot| {
            if let Some(quick) = slot.as_mut().filter(|quick| quick.home.is_some()) {
                quick.refit_pending = true;
            }
        });
    }
}

fn fit_current_overlay(window: HWND, prefs: &Preferences) -> bool {
    // SAFETY: read-only query on the workspace HWND. If its display was
    // removed, choose the remaining display nearest the workspace.
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    overlay(window, monitor, prefs).is_some_and(|frame| {
        window_frame(window).map(rect_edges) == Some(rect_edges(frame))
            || place_overlay(window, frame)
    })
}

fn place_overlay(window: HWND, frame: RECT) -> bool {
    place_frame(window, frame, HWND_TOPMOST, SWP_NOACTIVATE | SWP_SHOWWINDOW)
}

fn place_frame(window: HWND, frame: RECT, order: HWND, flags: SET_WINDOW_POS_FLAGS) -> bool {
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot.as_mut() {
            state.applying_frame = Some(frame);
        }
    });
    // SAFETY: changes the existing workspace HWND on its own thread.
    let placed = unsafe {
        SetWindowPos(
            window,
            order,
            frame.left,
            frame.top,
            frame.right - frame.left,
            frame.bottom - frame.top,
            flags,
        ) != 0
    };
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot.as_mut() {
            state.applying_frame = None;
        }
    });
    placed
}

fn restore(window: HWND, show: bool, prefs: &Preferences) -> bool {
    let home = STATE.with_borrow_mut(|slot| {
        let state = slot.as_mut()?;
        let home = state.home.take()?;
        state.drag_size = None;
        state.refit_pending = false;
        state.hidden_placement = (!home.visible && !show).then_some(home.placement);
        Some(home)
    });
    let Some(home) = home else { return false };
    let active = foreground();
    let return_focus = if active == window { home.previous } else { active };
    apply_placement(window, home.placement, home.visible, show);
    set_level(window, prefs.always_on_top);
    // SAFETY: the workspace and the foreground handle belong to this desktop.
    unsafe {
        if show {
            hidden(false);
            ShowWindow(window, SW_SHOW);
            SetForegroundWindow(window);
        } else if return_focus != window
            && IsWindow(return_focus) != 0
            && foreground() != return_focus
        {
            SetForegroundWindow(return_focus);
        }
    }
    refresh_tray(window, prefs);
    let resume_now = home.fullscreen && visible(window) && !minimized(window);
    if home.fullscreen && !resume_now {
        STATE.with_borrow_mut(|slot| {
            if let Some(state) = slot.as_mut() {
                state.resume_fullscreen = true;
            }
        });
    }
    resume_now
}

fn placement(window: HWND) -> Option<Placement> {
    let mut native = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: GetWindowPlacement fills the initialized buffer for our HWND.
    if unsafe { GetWindowPlacement(window, &mut native) } == 0 {
        return None;
    }
    let visible_frame = if native.showCmd as i32 == SW_SHOWNORMAL && visible(window) {
        VisibleFrame::capture(window)
    } else {
        None
    };
    Some(Placement { native, visible_frame })
}

fn apply_placement(
    window: HWND,
    Placement { native: mut placement, visible_frame }: Placement,
    was_visible: bool,
    show: bool,
) {
    let command = placement.showCmd as i32;
    placement.showCmd = match (was_visible, show, command) {
        (false, false, _) => SW_HIDE,
        (_, true, SW_SHOWMINIMIZED | SW_MINIMIZE)
            if placement.flags & WPF_RESTORETOMAXIMIZED != 0 =>
        {
            SW_SHOWMAXIMIZED
        }
        (_, true, SW_SHOWMINIMIZED | SW_MINIMIZE) => SW_RESTORE,
        (_, false, SW_SHOWNORMAL) => SW_SHOWNOACTIVATE,
        _ => command,
    } as u32;
    // SAFETY: placement was read from this HWND with GetWindowPlacement.
    let restored = unsafe {
        let dpi = GetDpiForWindow(window);
        let applied = SetWindowPlacement(window, &placement) != 0;
        // GPUI may apply the suggested rectangle during the DPI change.
        // Reapply the saved placement once the destination scale is active.
        applied && (dpi == GetDpiForWindow(window) || SetWindowPlacement(window, &placement) != 0)
    };
    let restored = restored && visible_frame.is_none_or(|frame| frame.restore(window));
    if !restored {
        eprintln!(
            "cordis-desktop: could not restore the window: {}",
            std::io::Error::last_os_error()
        );
    }
}

fn store_size(window: HWND) {
    let before =
        STATE.with_borrow_mut(|slot| slot.as_mut().and_then(|state| state.drag_size.take()));
    if let (Some((old_width, old_height)), Some((width, height))) = (before, window_size(window))
        && ((width - old_width).abs() >= 2.0 || (height - old_height).abs() >= 2.0)
    {
        let mut prefs = Preferences::load();
        prefs.width = Some(width);
        prefs.height = Some(height);
        save(&prefs);
    }
}

fn window_frame(window: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    // SAFETY: the RECT is writable and the workspace HWND is valid.
    (unsafe { GetWindowRect(window, &mut rect) } != 0).then_some(rect)
}

fn rect_edges(frame: RECT) -> (i32, i32, i32, i32) {
    (frame.left, frame.top, frame.right, frame.bottom)
}

fn window_size(window: HWND) -> Option<(f64, f64)> {
    let rect = window_frame(window)?;
    let scale = scale(window);
    Some((f64::from(rect.right - rect.left) / scale, f64::from(rect.bottom - rect.top) / scale))
}

fn save(prefs: &Preferences) {
    if let Err(error) = prefs.try_save() {
        eprintln!("cordis-desktop: the quick terminal size was not remembered: {error}");
    }
}

fn overlay(window: HWND, monitor: HMONITOR, prefs: &Preferences) -> Option<RECT> {
    let work_area = monitor_work_area(monitor)?;
    // SAFETY: the query buffers are writable and the handle is from the system.
    let scale = unsafe {
        let (mut x, mut y) = (0, 0);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) >= 0 && x > 0 {
            f64::from(x) / 96.0
        } else {
            self::scale(window)
        }
    };
    frame_for_work_area(work_area, scale, prefs.width.zip(prefs.height))
}

fn frame_for_work_area(r: RECT, scale: f64, size: Option<(f64, f64)>) -> Option<RECT> {
    let work_width = r.right - r.left;
    let work_height = r.bottom - r.top;
    if work_width <= 0 || work_height <= 0 {
        return None;
    }
    let visible = Frame {
        x: 0.0,
        y: 0.0,
        width: f64::from(work_width) / scale,
        height: f64::from(work_height) / scale,
    };
    let fitted = quick::overlay_frame(
        visible,
        size,
        (f64::from(cordis_ui::Chrome::WINDOWS_MIN_WIDTH), quick::MIN_HEIGHT),
    );
    let width = ((fitted.width * scale).round() as i32).min(work_width);
    let height = ((fitted.height * scale).round() as i32).min(work_height);
    let left = r.left + (work_width - width) / 2;
    Some(RECT { left, top: r.top, right: left + width, bottom: r.top + height })
}

fn scale(window: HWND) -> f64 {
    // SAFETY: read-only query on the workspace HWND.
    let dpi = unsafe { GetDpiForWindow(window) };
    f64::from(if dpi == 0 { 96 } else { dpi }) / 96.0
}

fn set_level(window: HWND, top: bool) {
    // SAFETY: this changes only the z order of the existing HWND.
    unsafe {
        SetWindowPos(
            window,
            if top { HWND_TOPMOST } else { HWND_NOTOPMOST },
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

fn foreground() -> HWND {
    // SAFETY: copies the current foreground handle.
    unsafe { GetForegroundWindow() }
}

fn visible(window: HWND) -> bool {
    // SAFETY: read-only query on the workspace HWND.
    unsafe { IsWindowVisible(window) != 0 }
}

fn minimized(window: HWND) -> bool {
    // SAFETY: read-only query on the workspace HWND.
    unsafe { IsIconic(window) != 0 }
}

fn outside(window: HWND) -> bool {
    if window.is_null() {
        return true;
    }
    let mut process = 0;
    // SAFETY: a read-only query with space for the process identifier.
    unsafe { GetWindowThreadProcessId(window, &mut process) };
    process != std::process::id()
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::rect_edges as rect;

    #[test]
    #[ignore = "requires the Windows desktop and GPUI compositor"]
    fn gpui_fullscreen_round_trip_restores_the_windows_workspace() {
        use gpui::{AppContext, Bounds, Empty, WindowBounds, WindowOptions, point, px, size};
        use std::rc::Rc;

        let result = Rc::new(RefCell::new(None));
        let completed = result.clone();
        gpui_platform::application().run(move |cx| {
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let bounds = Bounds::new(point(px(80.0), px(100.0)), size(px(880.0), px(560.0)));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: false,
                ..Default::default()
            };
            cx.open_window(options, move |window, cx| {
                let handle = hwnd(window).unwrap();
                STATE.with_borrow_mut(|state| {
                    *state = Some(State::new(handle, 0, mpsc::unbounded_channel().0));
                });
                window
                    .spawn(cx, async move |cx| {
                        let proof = verify_fullscreen_round_trip(handle, cx).await;
                        STATE.with_borrow_mut(Option::take);
                        completed.replace(Some(proof));
                        // Finish the native window's teardown with the GUI thread still alive.
                        let _ = cx.update(|window, _| window.remove_window());
                    })
                    .detach();
                cx.new(|_| Empty)
            })
            .unwrap();
        });
        result.borrow_mut().take().expect("the GPUI test finished").unwrap();
    }

    async fn verify_fullscreen_round_trip(
        window: HWND,
        cx: &mut AsyncWindowContext,
    ) -> Result<(), String> {
        let prefs = Preferences {
            enabled: true,
            menu_bar: false,
            auto_hide: false,
            ..Preferences::default()
        };
        let initial = placement(window).ok_or("the workspace did not have a placement")?;
        let mut frame = RECT::default();
        // SAFETY: this test owns the GPUI window and the buffer is writable.
        if unsafe { GetWindowRect(window, &mut frame) } == 0 {
            return Err("the workspace did not have a frame".into());
        }
        let point = POINT { x: frame.left + 20, y: frame.top + 20 };
        let toggle = |foreground| Action::Toggle { point, foreground };
        perform(window, Action::Fullscreen, prefs.clone(), cx).await;
        if !cx.update(|window, _| window.is_fullscreen()).unwrap_or(false) {
            return Err("the workspace did not enter fullscreen".into());
        }
        perform(window, toggle(window), prefs.clone(), cx).await;
        if !is_summoned() || cx.update(|window, _| window.is_fullscreen()).unwrap_or(true) {
            return Err("Quick Terminal did not leave fullscreen before placing the overlay".into());
        }
        perform(window, toggle(window), prefs.clone(), cx).await;
        if is_summoned() || !cx.update(|window, _| window.is_fullscreen()).unwrap_or(false) {
            return Err("dismissing Quick Terminal did not restore fullscreen".into());
        }
        perform(window, Action::Fullscreen, prefs.clone(), cx).await;
        let restored = placement(window).ok_or("the window lost its ordinary placement")?;
        if rect(restored.native.rcNormalPosition) != rect(initial.native.rcNormalPosition) {
            return Err(format!(
                "the ordinary frame moved from {:?} to {:?}",
                rect(initial.native.rcNormalPosition),
                rect(restored.native.rcNormalPosition)
            ));
        }
        perform(window, toggle(window), prefs.clone(), cx).await;
        if !is_summoned() {
            return Err("Quick Terminal did not pop up from the ordinary workspace".into());
        }
        let other = ProbeWindow::new();
        // Model the foreground reported when the shortcut is pressed. The
        // runner can place windows even when Windows denies it foreground activation.
        perform(window, toggle(other.0), prefs.clone(), cx).await;
        let previous = state(|state| state.home.as_ref().map(|home| home.previous)).flatten();
        if !is_summoned() || previous != Some(other.0) {
            return Err(
                "recalling Quick Terminal did not keep its home and update return focus".into()
            );
        }
        perform(window, toggle(window), prefs.clone(), cx).await;
        if is_summoned()
            || window_frame(window).map(rect)
                != restored.visible_frame.map(|frame| rect(frame.bounds))
        {
            return Err("dismissing the recalled overlay did not restore the ordinary frame".into());
        }
        perform(window, toggle(other.0), prefs.clone(), cx).await;
        // SAFETY: this test is minimizing its own overlay, leaving its saved home intact.
        unsafe { ShowWindow(window, SW_SHOWMINNOACTIVE) };
        perform(window, toggle(window), prefs.clone(), cx).await;
        let home = state(|state| state.home.as_ref().map(|home| home.placement.native)).flatten();
        if !is_summoned() || minimized(window) || !visible(window) {
            return Err("the shortcut did not reopen the minimized Quick Terminal".into());
        }
        if home
            .is_none_or(|home| rect(home.rcNormalPosition) != rect(initial.native.rcNormalPosition))
        {
            return Err("recalling Quick Terminal replaced the ordinary frame".into());
        }
        perform(window, Action::Fullscreen, prefs.clone(), cx).await;
        if is_summoned() || !cx.update(|window, _| window.is_fullscreen()).unwrap_or(false) {
            return Err("the fullscreen command left the workspace in Quick Terminal".into());
        }
        // SAFETY: this test is minimizing its own workspace window.
        unsafe { ShowWindow(window, SW_SHOWMINNOACTIVE) };
        perform(window, toggle(other.0), prefs.clone(), cx).await;
        if !is_summoned() || minimized(window) {
            return Err("Quick Terminal did not open from the minimized workspace".into());
        }
        perform(window, toggle(window), prefs.clone(), cx).await;
        if !minimized(window) || is_summoned() {
            return Err("dismissing Quick Terminal did not put the minimized workspace back".into());
        }
        perform(window, Action::Reveal, prefs.clone(), cx).await;
        if minimized(window) || !cx.update(|window, _| window.is_fullscreen()).unwrap_or(false) {
            return Err("revealing the workspace did not restore its saved fullscreen mode".into());
        }
        perform(window, Action::Fullscreen, prefs.clone(), cx).await;
        let restored = placement(window).ok_or("the minimized workspace lost its placement")?;
        if rect(restored.native.rcNormalPosition) != rect(initial.native.rcNormalPosition) {
            return Err(format!(
                "the minimized workspace frame moved from {:?} to {:?}",
                rect(initial.native.rcNormalPosition),
                rect(restored.native.rcNormalPosition)
            ));
        }
        // SAFETY: this test is maximizing and hiding its own workspace window.
        unsafe { ShowWindow(window, SW_SHOWMAXIMIZED) };
        perform(window, Action::Fullscreen, prefs.clone(), cx).await;
        unsafe { ShowWindow(window, SW_HIDE) };
        perform(window, toggle(other.0), prefs.clone(), cx).await;
        if !is_summoned() || !visible(window) {
            return Err("Quick Terminal did not open from the hidden workspace".into());
        }
        perform(window, toggle(window), prefs.clone(), cx).await;
        if visible(window) || is_summoned() {
            return Err("dismissing Quick Terminal did not hide the workspace again".into());
        }
        perform(window, Action::Reveal, prefs.clone(), cx).await;
        if !visible(window) || !cx.update(|window, _| window.is_fullscreen()).unwrap_or(false) {
            return Err("revealing the hidden workspace did not restore its fullscreen mode".into());
        }
        perform(window, Action::Fullscreen, prefs, cx).await;
        let restored = placement(window).ok_or("the hidden workspace lost its placement")?;
        if restored.native.showCmd as i32 != SW_SHOWMAXIMIZED
            || rect(restored.native.rcNormalPosition) != rect(initial.native.rcNormalPosition)
        {
            return Err(
                "the hidden workspace did not regain its maximized and normal frames".into()
            );
        }
        Ok(())
    }

    #[test]
    fn quick_terminal_fits_and_centres_in_the_destination_work_area() {
        let left = RECT { left: -1920, top: -40, right: 0, bottom: 1040 };
        assert_eq!(rect(frame_for_work_area(left, 1.5, None).unwrap()), (-1920, -40, 0, 320));
        assert_eq!(
            rect(frame_for_work_area(left, 1.5, Some((800.0, 260.0))).unwrap()),
            (-1560, -40, -360, 350)
        );
        let portrait = RECT { left: 1920, top: 48, right: 2944, bottom: 1200 };
        assert_eq!(
            rect(frame_for_work_area(portrait, 2.0, Some((1100.0, 800.0))).unwrap()),
            rect(portrait)
        );
        assert_eq!(
            rect(frame_for_work_area(portrait, 1.0, Some((700.0, 150.0))).unwrap()),
            (2082, 48, 2782, 248)
        );
    }

    struct ProbeWindow(HWND);

    impl ProbeWindow {
        fn new() -> Self {
            let class = wide("STATIC");
            // SAFETY: the two strings are NUL terminated. The test owns the new window.
            let window = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    class.as_ptr(),
                    class.as_ptr(),
                    WS_OVERLAPPEDWINDOW,
                    100,
                    120,
                    640,
                    480,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            assert!(!window.is_null());
            Self(window)
        }
    }

    impl Drop for ProbeWindow {
        fn drop(&mut self) {
            // SAFETY: this test owns a window on this thread.
            unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    #[ignore = "requires an interactive Windows taskbar"]
    fn taskbar_button_receives_progress_after_show_and_reveal() {
        use gpui::{AppContext, Empty, TitlebarOptions, WindowKind, WindowOptions};
        use std::rc::Rc;

        const CHILD: &str = "CORDIS_TASKBAR_PROGRESS_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let name =
                concat!(module_path!(), "::taskbar_button_receives_progress_after_show_and_reveal");
            let (_, name) = name.split_once("::").unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([name, "--exact", "--ignored", "--test-threads=1"])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success(), "taskbar progress test process exited with {status}");
            return;
        }

        let result = Rc::new(RefCell::new(None));
        let completed = Rc::clone(&result);
        gpui_platform::application().run(move |cx| {
            cx.set_app_identity("Cordis.Windows.TaskbarProgressTest", "Cordis progress test");
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let handle = cx
                .open_window(
                    WindowOptions {
                        show: false,
                        titlebar: Some(TitlebarOptions {
                            title: Some("Cordis progress test".into()),
                            ..Default::default()
                        }),
                        kind: WindowKind::Floating,
                        ..Default::default()
                    },
                    |_, cx| cx.new(|_| Empty),
                )
                .unwrap();
            handle
                .update(cx, |_, window, cx| {
                    let hwnd = hwnd(window).unwrap();
                    attach(window, cx);
                    window
                        .spawn(cx, async move |cx| {
                            completed.replace(Some(verify_taskbar_progress(hwnd, cx).await));
                            let _ = cx.update(|window, _| window.remove_window());
                        })
                        .detach();
                })
                .unwrap();
        });
        result.borrow_mut().take().expect("the GPUI test finished").unwrap();
        assert!(state(|_| ()).is_none());
    }

    async fn verify_taskbar_progress(
        window: HWND,
        cx: &mut AsyncWindowContext,
    ) -> Result<(), String> {
        use cordis_core::terminal::Progress;
        for (report, expected) in [
            (Progress::Part(45), taskbar::Status::Running(45)),
            (Progress::Paused(None), taskbar::Status::Paused(None)),
        ] {
            show_taskbar_progress([report].into_iter());
            assert_eq!(state(|quick| quick.taskbar_progress), Some(expected));
            if matches!(report, Progress::Part(_)) {
                cx.update(|window, _| window.activate_window())
                    .map_err(|error| error.to_string())?;
            } else {
                // SAFETY: reveal the test-owned window, as Quick Terminal does.
                unsafe { ShowWindow(window, SW_SHOW) };
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            let taskbar = loop {
                if let Some(taskbar) = state(|quick| quick.taskbar.clone()).flatten() {
                    break taskbar;
                }
                if Instant::now() >= deadline {
                    return Err(format!(
                        "Explorer did not create a taskbar button for {report:?} (visible: {})",
                        visible(window)
                    ));
                }
                cx.background_executor().timer(Duration::from_millis(16)).await;
            };
            expected.apply(&taskbar, window).map_err(|error| error.to_string())?;
            for status in [
                taskbar::Status::Failed(Some(0)),
                taskbar::Status::Indeterminate,
                taskbar::Status::Idle,
            ] {
                status.apply(&taskbar, window).map_err(|error| error.to_string())?;
            }
            // SAFETY: hide our own window so Explorer removes its button.
            unsafe { ShowWindow(window, SW_HIDE) };
            assert!(state(|quick| quick.taskbar.is_none()).unwrap());
            cx.background_executor().timer(Duration::from_millis(150)).await;
        }
        show_taskbar_progress(std::iter::empty());
        assert_eq!(state(|quick| quick.taskbar_progress), Some(taskbar::Status::Idle));
        Ok(())
    }

    #[test]
    fn native_placement_recovers_the_normal_minimized_and_hidden_maximized_window() {
        let probe = ProbeWindow::new();
        let window = probe.0;
        // SAFETY: every visibility change below targets the test-owned window.
        unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
        let normal = placement(window).unwrap();
        let overlay = RECT { left: 40, top: 40, right: 840, bottom: 320 };
        assert!(place_overlay(window, overlay));
        apply_placement(window, normal, true, false);
        assert_eq!(
            rect(placement(window).unwrap().native.rcNormalPosition),
            rect(normal.native.rcNormalPosition)
        );

        unsafe { ShowWindow(window, SW_SHOWMINNOACTIVE) };
        let minimized_placement = placement(window).unwrap();
        assert!(minimized(window));
        unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
        assert!(!minimized(window));
        assert!(place_overlay(window, overlay));
        apply_placement(window, minimized_placement, true, false);
        assert!(minimized(window));
        apply_placement(window, minimized_placement, true, true);
        assert!(!minimized(window));

        unsafe { ShowWindow(window, SW_SHOWMAXIMIZED) };
        let maximized = placement(window).unwrap();
        assert_eq!(maximized.native.showCmd as i32, SW_SHOWMAXIMIZED);
        unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
        assert_eq!(placement(window).unwrap().native.showCmd as i32, SW_SHOWNORMAL);
        assert!(place_overlay(window, overlay));
        apply_placement(window, maximized, false, false);
        assert!(!visible(window));
        apply_placement(window, maximized, true, true);
        assert_eq!(placement(window).unwrap().native.showCmd as i32, SW_SHOWMAXIMIZED);
    }

    #[test]
    fn quick_terminal_returns_to_the_visible_frame_when_it_differs_from_normal_placement() {
        let probe = ProbeWindow::new();
        let window = probe.0;
        // SAFETY: this test is showing its own window.
        unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
        let normal = placement(window).unwrap();
        let original = window_frame(window).unwrap();
        let arranged = RECT { top: original.top + 20, bottom: original.bottom + 20, ..original };
        assert!(place_overlay(window, arranged));
        let mut frame = placement(window).unwrap().visible_frame.unwrap();
        assert_eq!(rect(frame.bounds), rect(arranged));

        // A snapped HWND can report its pre-snap rectangle in rcNormalPosition.
        // Model that split while using a real HWND for the placement round trip.
        let overlay = RECT { left: 40, top: 40, right: 840, bottom: 320 };
        assert!(place_overlay(window, overlay));
        let saved = Placement { native: normal.native, visible_frame: Some(frame) };
        apply_placement(window, saved, true, false);
        assert_eq!(rect(window_frame(window).unwrap()), rect(arranged));

        frame.work_area.bottom += 1;
        assert!(place_overlay(window, overlay));
        let old_layout = Placement { visible_frame: Some(frame), ..saved };
        apply_placement(window, old_layout, true, false);
        assert_eq!(rect(window_frame(window).unwrap()), rect(original));
    }

    #[test]
    fn a_display_message_refits_the_overlay_without_replacing_the_ordinary_frame() {
        let probe = ProbeWindow::new();
        let window = probe.0;
        let prefs = Preferences {
            enabled: true,
            menu_bar: false,
            width: Some(640.0),
            height: Some(280.0),
            ..Preferences::default()
        };
        // SAFETY: this test shows and subclasses only its own window.
        unsafe {
            ShowWindow(window, SW_SHOWNOACTIVATE);
            assert_ne!(SetWindowSubclass(window, Some(window_proc), 0, 0), 0);
        }
        let original = window_frame(window).unwrap();
        let (actions, mut pending) = mpsc::unbounded_channel();
        let mut quick = State::new(window, 0, actions);
        quick.home = Some(Home {
            placement: placement(window).unwrap(),
            visible: true,
            previous: foreground(),
            fullscreen: false,
        });
        STATE.with_borrow_mut(|state| *state = Some(quick));
        let expected =
            overlay(window, unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) }, &prefs)
                .unwrap();
        let displaced = RECT { top: expected.top + 20, bottom: expected.bottom + 20, ..expected };

        for dragging in [false, true] {
            assert!(place_overlay(window, displaced));
            assert_eq!(rect(window_frame(window).unwrap()), rect(displaced));
            // SAFETY: these messages model a display notification without changing OS settings.
            unsafe {
                if dragging {
                    SendMessageW(window, WM_ENTERSIZEMOVE, 0, 0);
                }
                SendMessageW(window, WM_DISPLAYCHANGE, 32, 0);
            }
            if dragging {
                assert!(pending.try_recv().is_err());
                refit_overlay(window, &prefs);
                assert_eq!(rect(window_frame(window).unwrap()), rect(displaced));
                // The simulated drag left the size unchanged.
                unsafe { SendMessageW(window, WM_EXITSIZEMOVE, 0, 0) };
            }
            assert!(matches!(pending.try_recv().unwrap(), Action::Refit));
            refit_overlay(window, &prefs);
            assert_eq!(rect(window_frame(window).unwrap()), rect(expected));
            assert_eq!(state(|quick| quick.refit_pending), Some(false));
        }

        assert!(is_summoned());
        assert!(!restore(window, false, &prefs));
        assert_eq!(rect(window_frame(window).unwrap()), rect(original));
    }

    #[test]
    fn closing_to_the_tray_keeps_the_maximized_placement_for_reveal() {
        let probe = ProbeWindow::new();
        let window = probe.0;
        let prefs = Preferences { enabled: true, menu_bar: true, ..Preferences::default() };
        let mut quick = State::new(window, 0, mpsc::unbounded_channel().0);
        // The tray status is already installed for these preferences.
        quick.tray = true;
        STATE.with_borrow_mut(|state| *state = Some(quick));
        // SAFETY: every visibility change below targets the test-owned window.
        unsafe { ShowWindow(window, SW_SHOWMAXIMIZED) };
        let original = placement(window).unwrap().native;
        close(window, &prefs);
        assert!(!visible(window));
        let saved = state(|state| state.hidden_placement).flatten().unwrap();
        assert_eq!(saved.native.showCmd as i32, SW_SHOWMAXIMIZED);
        show_main(window, &prefs);
        let restored = placement(window).unwrap().native;
        assert!(visible(window));
        assert_eq!(restored.showCmd as i32, SW_SHOWMAXIMIZED);
        assert_eq!(rect(restored.rcNormalPosition), rect(original.rcNormalPosition));
        STATE.with_borrow_mut(Option::take);
    }

    #[test]
    fn dpi_message_keeps_the_new_dpi_and_uses_the_overlay_frame_while_placing() {
        let mut observed: Option<(WPARAM, RECT)> = None;
        let window = ProbeWindow::new();
        let mut quick = State::new(window.0, 0, mpsc::unbounded_channel().0);
        let target = RECT { left: -1800, top: 20, right: -200, bottom: 420 };
        quick.applying_frame = Some(target);
        STATE.with_borrow_mut(|state| *state = Some(quick));
        let mut suggested = RECT { left: 20, top: 20, right: 820, bottom: 300 };
        let dpi = 144 | (144 << 16);
        // SAFETY: the fixture and both subclasses belong to this thread.
        // The observed value and source rectangle outlive both messages.
        unsafe {
            assert_ne!(
                SetWindowSubclass(
                    window.0,
                    Some(record_dpi),
                    1,
                    (&mut observed as *mut _) as usize
                ),
                0
            );
            assert_ne!(SetWindowSubclass(window.0, Some(window_proc), 0, 0), 0);
            SendMessageW(window.0, WM_DPICHANGED, dpi, (&mut suggested as *mut RECT) as LPARAM);
        }
        let (seen_dpi, seen_frame) = observed.take().unwrap();
        assert_eq!(seen_dpi, dpi);
        assert_eq!(rect(seen_frame), rect(target));
        STATE.with_borrow_mut(|state| state.as_mut().unwrap().applying_frame = None);
        // SAFETY: still using the test-owned window and the same live rectangle.
        unsafe {
            SendMessageW(window.0, WM_DPICHANGED, dpi, (&mut suggested as *mut RECT) as LPARAM);
        }
        assert_eq!(rect(observed.unwrap().1), rect(suggested));
    }

    unsafe extern "system" fn record_dpi(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        observation: usize,
    ) -> LRESULT {
        if message == WM_DPICHANGED {
            // SAFETY: the test sends a writable RECT and keeps the observation alive.
            unsafe {
                *(observation as *mut Option<(WPARAM, RECT)>) =
                    Some((wparam, *(lparam as *const RECT)))
            };
            return 0;
        }
        // SAFETY: all original message arguments are passed unchanged.
        unsafe { DefSubclassProc(window, message, wparam, lparam) }
    }
}
