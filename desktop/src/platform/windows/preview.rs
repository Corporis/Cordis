//! A read-only preview through the handlers registered with Windows Explorer.

use std::cell::{Cell, RefCell};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use windows::Win32::Foundation::{HWND as ShellWindow, RECT as ShellRect, SIZE};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CLSIDFromString, CoCreateInstance, STGM_READ, STGM_SHARE_DENY_WRITE,
};
use windows::Win32::UI::Shell::PropertiesSystem::IInitializeWithStream;
use windows::Win32::UI::Shell::{
    ASSOCF_INIT_DEFAULTTOSTAR, ASSOCSTR_SHELLEXTENSION, AssocQueryStringW, IPreviewHandler,
    IPreviewHandlerVisuals, IShellItemImageFactory, SHCreateItemFromParsingName,
    SHCreateStreamOnFileEx, SIIGBF_THUMBNAILONLY,
};
use windows::core::{Interface, PCWSTR, PWSTR, w};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    BITMAP, BeginPaint, COLOR_WINDOW, COLOR_WINDOWTEXT, CreateCompatibleDC, CreateFontIndirectW,
    DEFAULT_GUI_FONT, DeleteDC, DeleteObject, EndPaint, FillRect, GetMonitorInfoW, GetObjectW,
    GetStockObject, GetSysColor, HALFTONE, HBITMAP, HDC, HFONT, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, PAINTSTRUCT, RDW_ALLCHILDREN,
    RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RedrawWindow, RestoreDC, SRCCOPY, SaveDC, SelectObject,
    SetBkColor, SetBrushOrgEx, SetStretchBltMode, SetTextColor, StretchBlt,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemServices::{SS_CENTER, SS_CENTERIMAGE};
use windows_sys::Win32::UI::Controls::{
    DRAWITEMSTRUCT, EM_GETMARGINS, EM_SETMARGINS, ODS_DISABLED, ODS_FOCUS, ODS_NOFOCUSRECT,
    ODS_SELECTED, ODT_BUTTON,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, SystemParametersInfoForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, GetKeyState, IsWindowEnabled, SetFocus, VK_CONTROL, VK_DOWN, VK_END,
    VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::theme::{ButtonState, DARK_SURFACE, DARK_TEXT, brush, draw_button};
use super::{active_window, files::Apartment, open_no_follow, wide};

const PREVIOUS: usize = 1;
const NEXT: usize = 2;
const PAGE_COUNT: usize = 3;
const WIDTH: i32 = 740;
const HEIGHT: i32 = 560;
const BAR_HEIGHT: i32 = 34;
const TEXT_LIMIT: u64 = 512 * 1024;
const STEP: u32 = WM_APP + 0x141;
const REFRESH_THEME: u32 = WM_APP + 0x143;
const DARK_PROPERTY: PCWSTR = w!("CordisPreviewDark");
const DARK_BODY: COLORREF = 0x202020;

thread_local! {
    static PREVIEW: RefCell<Option<Preview>> = const { RefCell::new(None) };
    static PREFERRED_DARK: Cell<Option<bool>> = const { Cell::new(None) };
    static THEME_PENDING: Cell<bool> = const { Cell::new(false) };
}

struct Preview {
    window: HWND,
    previous: HWND,
    next: HWND,
    page_count: HWND,
    body: HWND,
    paths: Vec<PathBuf>,
    index: usize,
    font: Option<Font>,
    content: Option<Content>,
    _apartment: Apartment,
}

struct Font {
    dpi: u32,
    handle: HFONT,
}

impl Drop for Font {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: this is the font created for this preview.
            unsafe { DeleteObject(self.handle) };
        }
    }
}

enum Content {
    Handler { handler: IPreviewHandler, dark: bool },
    Bitmap,
    Text,
}

impl Drop for Content {
    fn drop(&mut self) {
        if let Self::Handler { handler, .. } = self {
            // SAFETY: the preview owns the initialized handler.
            unsafe {
                let _ = handler.Unload();
            }
        }
    }
}

pub(crate) fn quick_look(paths: &[String]) -> bool {
    display(paths, None)
}

pub(crate) fn replace_quick_look(expected: &[String], paths: &[String]) -> bool {
    display(paths, Some(expected))
}

pub(crate) fn set_quick_look_scheme(preferred: Option<bool>) {
    if PREFERRED_DARK.replace(preferred) != preferred {
        refresh_quick_look_appearance();
    }
}

pub(super) fn refresh_quick_look_appearance() {
    if let Some(window) = PREVIEW.with_borrow(|slot| slot.as_ref().map(|preview| preview.window)) {
        // SAFETY: this live preview belongs to the GUI thread. Defer the COM call.
        unsafe { PostMessageW(window, REFRESH_THEME, 0, 0) };
    } else {
        THEME_PENDING.set(true);
    }
}

fn preview_dark() -> bool {
    super::preferences::dark_controls(PREFERRED_DARK.get())
}

fn display(paths: &[String], expected: Option<&[String]>) -> bool {
    let active = PREVIEW.with_borrow(|slot| {
        slot.as_ref()
            .filter(|preview| {
                expected.is_none_or(|expected| {
                    preview.paths.len() == expected.len()
                        && preview
                            .paths
                            .iter()
                            .zip(expected)
                            .all(|(path, original)| path == Path::new(original))
                })
            })
            .map(|preview| preview.window)
    });
    if expected.is_some() && active.is_none() {
        return true;
    }
    if paths.is_empty() {
        return active.is_some_and(|window| {
            // SAFETY: this is our own native preview window on the current thread.
            unsafe { DestroyWindow(window) != 0 }
        });
    }
    let paths: Vec<_> = paths.iter().map(PathBuf::from).filter(|path| path.is_absolute()).collect();
    if paths.is_empty() {
        return false;
    }
    if let Some(window) = active {
        PREVIEW.with_borrow_mut(|slot| {
            if let Some(preview) = slot.as_mut() {
                preview.index =
                    if expected.is_some() { preview.index.min(paths.len() - 1) } else { 0 };
                preview.paths = paths;
            }
        });
        show_page(window, 0);
        if expected.is_none() {
            // SAFETY: the existing preview HWND belongs to this thread.
            unsafe { SetForegroundWindow(window) };
        }
        return true;
    }
    let Some(window) = create_preview(paths, active_window()) else { return false };
    // SAFETY: the preview window was created on this thread.
    unsafe {
        ShowWindow(window, SW_SHOWNORMAL);
        SetFocus(window);
    }
    true
}

fn create_preview(paths: Vec<PathBuf>, owner: HWND) -> Option<HWND> {
    let apartment = Apartment::enter()?;
    let class = window_class()?;
    let ((x, y, width, height), dpi) = initial_frame(owner);
    // SAFETY: all window classes and strings are valid through creation;
    // this top-level window is owned by the active Cordis window.
    unsafe {
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            w!("Preview").as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            width,
            height,
            owner,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if window.is_null() {
            return None;
        }
        let actual_dpi = window_dpi(window);
        SetWindowLongPtrW(window, GWLP_USERDATA, actual_dpi as isize);
        let previous = child(window, "BUTTON", "Previous", WS_TABSTOP, PREVIOUS);
        let next = child(window, "BUTTON", "Next", WS_TABSTOP, NEXT);
        let page_count = child(window, "STATIC", "", SS_CENTER | SS_CENTERIMAGE, PAGE_COUNT);
        apply_theme(window, preview_dark());
        PREVIEW.with_borrow_mut(|slot| {
            *slot = Some(Preview {
                window,
                previous,
                next,
                page_count,
                body: null_mut(),
                paths,
                index: 0,
                font: None,
                content: None,
                _apartment: apartment,
            })
        });
        if actual_dpi != dpi {
            let ((x, y, width, height), _) = initial_frame(window);
            SetWindowPos(window, null_mut(), x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        show_page(window, 0);
        (IsWindow(window) != 0).then_some(window)
    }
}

fn window_dpi(window: HWND) -> u32 {
    // SAFETY: these getters have no pointer arguments other than the optional window.
    unsafe {
        let dpi = GetDpiForWindow(window);
        if dpi == 0 { GetDpiForSystem().max(USER_DEFAULT_SCREEN_DPI) } else { dpi }
    }
}

fn initial_frame(window: HWND) -> ((i32, i32, i32, i32), u32) {
    let dpi = window_dpi(window);
    let mut info =
        MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: the monitor and window are queried into local output buffers.
    unsafe {
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
            return ((CW_USEDEFAULT, CW_USEDEFAULT, scaled(WIDTH, dpi), scaled(HEIGHT, dpi)), dpi);
        }
        let mut around = info.rcWork;
        if !window.is_null() {
            GetWindowRect(window, &mut around);
        }
        let work = info.rcWork;
        let width = scaled(WIDTH, dpi).min(work.right - work.left);
        let height = scaled(HEIGHT, dpi).min(work.bottom - work.top);
        let x = (around.left + (around.right - around.left - width) / 2)
            .clamp(work.left, work.right - width);
        let y = (around.top + (around.bottom - around.top - height) / 2)
            .clamp(work.top, work.bottom - height);
        ((x, y, width, height), dpi)
    }
}

fn scaled(points: i32, dpi: u32) -> i32 {
    (points * dpi as i32 + USER_DEFAULT_SCREEN_DPI as i32 / 2) / USER_DEFAULT_SCREEN_DPI as i32
}

fn window_class() -> Option<&'static [u16]> {
    static CLASS: OnceLock<Option<Vec<u16>>> = OnceLock::new();
    CLASS
        .get_or_init(|| {
            let name = wide("CordisDocumentPreview");
            // SAFETY: the class name is kept for the life of the process.
            let atom = unsafe {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hInstance: GetModuleHandleW(null()),
                    hbrBackground: (COLOR_WINDOW + 1) as isize as _,
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    lpszClassName: name.as_ptr(),
                    ..Default::default()
                })
            };
            (atom != 0).then_some(name)
        })
        .as_deref()
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match (message, wparam) {
        (WM_KEYDOWN, _) if preview_key(window, null_mut(), wparam as u16, false) => {
            return 0;
        }
        (STEP, 0 | 1) => {
            show_page(window, if wparam == 0 { -1 } else { 1 });
            return 0;
        }
        (WM_COMMAND, _) if matches!(wparam as u16 as usize, PREVIOUS | NEXT) => {
            // SAFETY: defer handler unload until the button notification has returned.
            unsafe { PostMessageW(window, STEP, usize::from(wparam as u16 as usize == NEXT), 0) };
            return 0;
        }
        (WM_DPICHANGED, _) if lparam != 0 => {
            let dpi = (wparam >> 16) as u16;
            // SAFETY: Win32 supplies a suggested frame for the duration of this message.
            unsafe {
                if dpi != 0 {
                    // The HWND retains its DPI even while a preview handler pumps messages.
                    SetWindowLongPtrW(window, GWLP_USERDATA, dpi as isize);
                }
                let frame = *(lparam as *const RECT);
                SetWindowPos(
                    window,
                    null_mut(),
                    frame.left,
                    frame.top,
                    frame.right - frame.left,
                    frame.bottom - frame.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let layout_needed = PREVIEW.with_borrow(|slot| {
                slot.as_ref().is_some_and(|preview| {
                    preview.window == window
                        && preview.font.as_ref().is_none_or(|font| font.dpi != u32::from(dpi))
                })
            });
            if layout_needed {
                layout_window(window);
            }
            return 0;
        }
        (WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE | REFRESH_THEME, _) => {
            refresh_theme(window);
        }
        (WM_ERASEBKGND | WM_CTLCOLORSTATIC | WM_DRAWITEM, _) if uses_dark_controls(window) => {
            // SAFETY: Win32 supplies a drawing context or an item valid for the message.
            unsafe {
                match message {
                    WM_ERASEBKGND => {
                        let context = wparam as HDC;
                        let mut rect = RECT::default();
                        GetClientRect(window, &mut rect);
                        return FillRect(context, &rect, brush(context, DARK_SURFACE)) as LRESULT;
                    }
                    WM_CTLCOLORSTATIC => {
                        let context = wparam as HDC;
                        let background = if GetDlgCtrlID(lparam as HWND) == PAGE_COUNT as i32 {
                            DARK_SURFACE
                        } else {
                            DARK_BODY
                        };
                        SetBkColor(context, background);
                        SetTextColor(context, DARK_TEXT);
                        return brush(context, background) as LRESULT;
                    }
                    WM_DRAWITEM => {
                        if let Some(item) = (lparam as *const DRAWITEMSTRUCT).as_ref()
                            && item.CtlType == ODT_BUTTON
                            && matches!(item.CtlID as usize, PREVIOUS | NEXT)
                        {
                            draw_navigation_button(item);
                            return 1;
                        }
                    }
                    _ => {}
                }
            }
        }
        (WM_SIZE, _) => layout_window(window),
        (WM_DESTROY, _) => {
            drop(take_window(window));
        }
        (WM_NCDESTROY, _) => {
            // SAFETY: this removes the preview's own non-owning flag before HWND destruction.
            unsafe { RemovePropW(window, DARK_PROPERTY.as_ptr()) };
        }
        _ => {}
    }
    // SAFETY: forwards the original procedure arguments.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn uses_dark_controls(window: HWND) -> bool {
    // SAFETY: this is a flag stored on the preview HWND, with no associated allocation.
    unsafe { !GetPropW(window, DARK_PROPERTY.as_ptr()).is_null() }
}

fn refresh_theme(window: HWND) {
    apply_theme(window, preview_dark());
    let Some(mut preview) = take_window(window) else {
        THEME_PENDING.set(true);
        return;
    };
    let dark = uses_dark_controls(window);
    if let Some(Content::Handler { handler, dark: previous }) = &mut preview.content
        && *previous != dark
    {
        *previous = dark;
        // COM may pump messages. The preview is out of the state borrow during the call.
        set_handler_colors(handler, dark);
    }
    store_preview(preview);
}

fn apply_theme(window: HWND, dark: bool) {
    if dark == uses_dark_controls(window) {
        return;
    }
    // SAFETY: controls belong to the preview and the DWM flag is passed by value through a buffer.
    unsafe {
        if dark {
            if SetPropW(window, DARK_PROPERTY.as_ptr(), 1 as _) == 0 {
                return;
            }
        } else {
            RemovePropW(window, DARK_PROPERTY.as_ptr());
        }
        let dark_frame = i32::from(dark);
        DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&raw const dark_frame).cast(),
            std::mem::size_of_val(&dark_frame) as u32,
        );
        let style = if dark { BS_OWNERDRAW } else { BS_PUSHBUTTON };
        for id in [PREVIOUS, NEXT] {
            let control = GetDlgItem(window, id as i32);
            if !control.is_null() {
                SendMessageW(control, BM_SETSTYLE, style as WPARAM, 1);
            }
        }
        RedrawWindow(
            window,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN,
        );
    }
}

fn draw_navigation_button(item: &DRAWITEMSTRUCT) {
    draw_button(
        item.hwndItem,
        item.hDC,
        item.rcItem,
        ButtonState {
            focused: item.itemState & (ODS_FOCUS | ODS_NOFOCUSRECT) == ODS_FOCUS,
            default: false,
            pressed: item.itemState & ODS_SELECTED != 0,
            disabled: item.itemState & ODS_DISABLED != 0,
        },
    );
}

fn layout_window(window: HWND) {
    if let Some(mut preview) = take_window(window) {
        preview.layout();
        store_preview(preview);
    }
}

fn store_preview(preview: Preview) {
    // SAFETY: layout and preview handlers can pump messages that close this HWND.
    if unsafe { IsWindow(preview.window) } == 0 {
        return;
    }
    let superseded = PREVIEW.with_borrow_mut(|slot| {
        if slot.is_some() {
            Some(preview)
        } else {
            *slot = Some(preview);
            None
        }
    });
    if let Some(superseded) = superseded {
        // A reentrant request opened another preview while this one was
        // rendering. Unload the old handler outside the state borrow.
        let window = superseded.window;
        drop(superseded);
        // SAFETY: the handle still belongs to the superseded preview if it survived unloading.
        unsafe {
            if IsWindow(window) != 0 {
                DestroyWindow(window);
            }
        }
    } else if THEME_PENDING.replace(false) {
        // An appearance update arrived while a native handler held the preview.
        refresh_quick_look_appearance();
    }
}

fn preview_key(window: HWND, control: HWND, key: u16, editing: bool) -> bool {
    // SAFETY: the target window and control belong to this preview's thread.
    unsafe {
        match key {
            VK_ESCAPE => PostMessageW(window, WM_CLOSE, 0, 0) != 0,
            VK_SPACE if control.is_null() || editing => PostMessageW(window, WM_CLOSE, 0, 0) != 0,
            VK_TAB => {
                let next =
                    GetNextDlgTabItem(window, control, i32::from(GetKeyState(VK_SHIFT as i32) < 0));
                if !next.is_null() {
                    SetFocus(next);
                }
                true
            }
            VK_LEFT | VK_RIGHT if !editing => {
                PostMessageW(window, STEP, usize::from(key == VK_RIGHT), 0) != 0
            }
            VK_PRIOR | VK_NEXT if GetKeyState(VK_CONTROL as i32) < 0 => {
                PostMessageW(window, STEP, usize::from(key == VK_NEXT), 0) != 0
            }
            VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_HOME | VK_END if !editing => {
                let action = match key {
                    VK_UP => SB_LINEUP,
                    VK_DOWN => SB_LINEDOWN,
                    VK_PRIOR => SB_PAGEUP,
                    VK_NEXT => SB_PAGEDOWN,
                    VK_HOME => SB_TOP,
                    _ => SB_BOTTOM,
                };
                let body = PREVIEW.with_borrow(|slot| {
                    slot.as_ref()
                        .filter(|preview| preview.window == window)
                        .and_then(Preview::text_body)
                });
                if let Some(body) = body {
                    SendMessageW(body, WM_VSCROLL, action as WPARAM, 0);
                }
                body.is_some()
            }
            _ => false,
        }
    }
}

unsafe extern "system" fn control_proc(
    control: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    editing: usize,
) -> LRESULT {
    // SAFETY: this subclass is only installed on controls the preview creates.
    unsafe {
        match message {
            WM_KEYDOWN if preview_key(GetParent(control), control, wparam as u16, editing != 0) => {
                return 0;
            }
            WM_CHAR
                if matches!(wparam as u16, VK_ESCAPE | VK_TAB)
                    || (editing != 0 && wparam as u16 == VK_SPACE) =>
            {
                return 0;
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(control, Some(control_proc), id);
            }
            _ => {}
        }
        DefSubclassProc(control, message, wparam, lparam)
    }
}

fn take_window(window: HWND) -> Option<Preview> {
    PREVIEW.with_borrow_mut(|slot| {
        if slot.as_ref().is_some_and(|preview| preview.window == window) {
            slot.take()
        } else {
            None
        }
    })
}

fn show_page(window: HWND, delta: isize) {
    // COM can dispatch messages while creating or unloading a handler.
    let Some(mut preview) = take_window(window) else { return };
    let index = preview.index.saturating_add_signed(delta).min(preview.paths.len() - 1);
    if delta != 0 && index == preview.index {
        store_preview(preview);
        return;
    }
    preview.index = index;
    let path = preview.paths[preview.index].clone();
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let browsing = preview.paths.len() > 1;
    let caption = wide(name.as_ref());
    let count = wide(format!("{} / {}", preview.index + 1, preview.paths.len()));
    // SAFETY: all controls belong to the live preview on this thread.
    unsafe {
        let focused = GetFocus();
        let restore_text_focus = !preview.body.is_null() && focused == preview.body;
        drop(preview.content.take());
        if !preview.body.is_null() {
            DestroyWindow(preview.body);
        }
        SetWindowTextW(preview.window, caption.as_ptr());
        SetWindowTextW(preview.page_count, count.as_ptr());
        let navigation = if browsing { SW_SHOWNA } else { SW_HIDE };
        for control in [preview.previous, preview.page_count, preview.next] {
            ShowWindow(control, navigation);
        }
        EnableWindow(preview.previous, i32::from(preview.index > 0));
        EnableWindow(preview.next, i32::from(preview.index + 1 < preview.paths.len()));
        preview.body = child(preview.window, "STATIC", "", WS_CLIPCHILDREN, 0);
        preview.layout();
        let readable = open_no_follow(std::fs::OpenOptions::new().read(true), &path).is_ok();
        let dark = uses_dark_controls(preview.window);
        if let Some(handler) = readable.then(|| handler(&path, preview.body, dark)).flatten() {
            preview.content = Some(Content::Handler { handler, dark });
        } else if readable
            && thumbnail(&path).is_some_and(|bitmap| install_thumbnail(preview.body, bitmap))
        {
            preview.content = Some(Content::Bitmap);
        } else {
            DestroyWindow(preview.body);
            let text =
                text(&path).unwrap_or_else(|| "No preview is available for this file.".into());
            preview.body = child(
                preview.window,
                "EDIT",
                &text,
                WS_TABSTOP | WS_VSCROLL | ES_MULTILINE as u32 | ES_READONLY as u32,
                0,
            );
            preview.content = Some(Content::Text);
        }
        preview.layout();
        if restore_text_focus && preview.text_body().is_some() {
            SetFocus(preview.body);
        } else if restore_text_focus
            || ((focused == preview.previous || focused == preview.next)
                && IsWindowEnabled(focused) == 0)
        {
            SetFocus(preview.window);
        }
    }
    store_preview(preview);
}

impl Preview {
    fn text_body(&self) -> Option<HWND> {
        (matches!(self.content, Some(Content::Text)) && !self.body.is_null()).then_some(self.body)
    }

    fn layout(&mut self) {
        // SAFETY: this is our window and GWLP_USERDATA holds its last DPI.
        let dpi = unsafe { GetWindowLongPtrW(self.window, GWLP_USERDATA) } as u32;
        if self.font.as_ref().is_none_or(|font| font.dpi != dpi) {
            // Keep the previous font alive until each old control has switched.
            let old = self.font.replace(Font::new(dpi));
            for control in [self.previous, self.page_count, self.next, self.body] {
                self.apply_font(control);
            }
            drop(old);
        } else {
            self.apply_font(self.body);
        }
        let px = |points| scaled(points, dpi);
        // SAFETY: the stored handles belong to this window while it is being sized.
        unsafe {
            let mut rect = RECT::default();
            if GetClientRect(self.window, &mut rect) == 0 {
                return;
            }
            let bar = if self.paths.len() > 1 {
                let inset = px(8).min(rect.right / 8);
                let gap = px(6).min(rect.right / 10);
                let available = rect.right - 2 * inset - 2 * gap;
                let button = px(84).min(available / 3);
                let count = px(80).min(available - 2 * button);
                let mut x = inset;
                for (control, width) in
                    [(self.previous, button), (self.page_count, count), (self.next, button)]
                {
                    MoveWindow(control, x, px(5), width, px(24), 1);
                    x += width + gap;
                }
                px(BAR_HEIGHT)
            } else {
                0
            };
            if !self.body.is_null() {
                MoveWindow(self.body, 0, bar, rect.right, (rect.bottom - bar).max(0), 1);
            }
            if let Some(body) = self.text_body() {
                let margin = px(12).min(rect.right / 5);
                let margins = (margin | (margin << 16)) as LPARAM;
                if SendMessageW(body, EM_GETMARGINS, 0, 0) != margins {
                    SendMessageW(
                        body,
                        EM_SETMARGINS,
                        (EC_LEFTMARGIN | EC_RIGHTMARGIN) as WPARAM,
                        margins,
                    );
                }
            }
            if let Some(Content::Handler { handler, .. }) = &self.content {
                let area = shell_rect(self.body);
                let _ = handler.SetRect(&area);
            }
        }
    }

    fn apply_font(&self, control: HWND) {
        if control.is_null() {
            return;
        }
        // SAFETY: the window is ours. The preview retains the font for its controls.
        unsafe {
            let font = self.font.as_ref().map_or(null_mut(), |font| font.handle);
            let font = if font.is_null() { GetStockObject(DEFAULT_GUI_FONT) } else { font };
            if SendMessageW(control, WM_GETFONT, 0, 0) as usize != font as usize {
                SendMessageW(control, WM_SETFONT, font as usize, 1);
            }
        }
    }
}

impl Font {
    fn new(dpi: u32) -> Self {
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        // SAFETY: SPI_GETNONCLIENTMETRICS fills the sized output buffer.
        let handle = unsafe {
            if SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS,
                metrics.cbSize,
                (&mut metrics as *mut NONCLIENTMETRICSW).cast(),
                0,
                dpi,
            ) != 0
            {
                CreateFontIndirectW(&metrics.lfMessageFont)
            } else {
                null_mut()
            }
        };
        Self { dpi, handle }
    }
}

fn child(parent: HWND, class: &str, title: &str, style: u32, id: usize) -> HWND {
    let editing = class == "EDIT";
    let class = wide(class);
    let title = wide(title);
    // SAFETY: Windows copies both strings during creation.
    unsafe {
        let child = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            0,
            0,
            0,
            0,
            parent,
            id as HMENU,
            GetModuleHandleW(null()),
            null(),
        );
        if !child.is_null() && (editing || id == PREVIOUS || id == NEXT) {
            SetWindowSubclass(child, Some(control_proc), 0, usize::from(editing));
        }
        child
    }
}

fn shell_rect(window: HWND) -> ShellRect {
    let mut rect = RECT::default();
    // SAFETY: copies the client rectangle of the preview control.
    unsafe { GetClientRect(window, &mut rect) };
    ShellRect { left: 0, top: 0, right: rect.right, bottom: rect.bottom }
}

fn set_handler_colors(handler: &IPreviewHandler, dark: bool) {
    let Ok(visuals) = handler.cast::<IPreviewHandlerVisuals>() else { return };
    use windows::Win32::Foundation::COLORREF;
    // SAFETY: use the supported preview interface and documented system colors.
    unsafe {
        let (paper, text) = if dark {
            (DARK_BODY, DARK_TEXT)
        } else {
            (GetSysColor(COLOR_WINDOW), GetSysColor(COLOR_WINDOWTEXT))
        };
        let _ = visuals.SetBackgroundColor(COLORREF(paper));
        let _ = visuals.SetTextColor(COLORREF(text));
    }
}

fn handler(path: &Path, window: HWND, dark: bool) -> Option<IPreviewHandler> {
    let ext = path.extension()?.to_str()?;
    if !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let extension = wide(format!(".{ext}"));
    let path = wide(path);
    // SAFETY: use an out-of-process registered preview handler initialized
    // with a read-only stream. The document is never launched as a file.
    unsafe {
        let mut clsid = [0; 64];
        let mut count = clsid.len() as u32;
        AssocQueryStringW(
            ASSOCF_INIT_DEFAULTTOSTAR,
            ASSOCSTR_SHELLEXTENSION,
            PCWSTR(extension.as_ptr()),
            w!("{8895b1c6-b41f-4c1c-a562-0d564250836f}"),
            Some(PWSTR(clsid.as_mut_ptr())),
            &mut count,
        )
        .ok()
        .ok()?;
        let clsid = CLSIDFromString(PCWSTR(clsid.as_ptr())).ok()?;
        let handler: IPreviewHandler = CoCreateInstance(&clsid, None, CLSCTX_LOCAL_SERVER).ok()?;
        let init: IInitializeWithStream = handler.cast().ok()?;
        let stream = SHCreateStreamOnFileEx(
            PCWSTR(path.as_ptr()),
            (STGM_READ | STGM_SHARE_DENY_WRITE).0,
            0,
            false,
            None,
        )
        .ok()?;
        init.Initialize(&stream, STGM_READ.0).ok()?;
        if dark {
            set_handler_colors(&handler, dark);
        }
        let started = handler
            .SetWindow(ShellWindow(window), &shell_rect(window))
            .and_then(|_| handler.DoPreview());
        if started.is_err() {
            let _ = handler.Unload();
            return None;
        }
        Some(handler)
    }
}

fn thumbnail(path: &Path) -> Option<HBITMAP> {
    let path = wide(path);
    // SAFETY: the Shell returns a caller-owned bitmap and never opens the file's normal verb.
    unsafe {
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None).ok()?;
        item.GetImage(SIZE { cx: 640, cy: 440 }, SIIGBF_THUMBNAILONLY).ok().map(|bitmap| bitmap.0)
    }
}

// On success the control owns the bitmap until WM_NCDESTROY.
fn install_thumbnail(body: HWND, bitmap: HBITMAP) -> bool {
    if bitmap.is_null() {
        return false;
    }
    // SAFETY: the bitmap is caller-owned and the body is a fresh preview control on this thread.
    unsafe {
        if SetWindowSubclass(body, Some(thumbnail_proc), 0, bitmap as usize) == 0 {
            DeleteObject(bitmap);
            return false;
        }
        InvalidateRect(body, null(), 0);
    }
    true
}

unsafe extern "system" fn thumbnail_proc(
    body: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    bitmap: usize,
) -> LRESULT {
    // SAFETY: the subclass owns the bitmap and Win32 supplies the paint DCs.
    unsafe {
        match message {
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let context = BeginPaint(body, &mut paint);
                draw_thumbnail(body, context, bitmap as HBITMAP);
                EndPaint(body, &paint);
                return 0;
            }
            WM_PRINTCLIENT => {
                draw_thumbnail(body, wparam as HDC, bitmap as HBITMAP);
                return 0;
            }
            WM_ERASEBKGND => return 1, // The paint pass fills the entire background.
            WM_SIZE => {
                // Resizing changes the area occupied by both the image and its margins.
                InvalidateRect(body, null(), 0);
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(body, Some(thumbnail_proc), id);
                DeleteObject(bitmap as HBITMAP);
            }
            _ => {}
        }
        DefSubclassProc(body, message, wparam, lparam)
    }
}

fn draw_thumbnail(body: HWND, context: HDC, bitmap: HBITMAP) {
    let mut bounds = RECT::default();
    let mut info = BITMAP::default();
    // SAFETY: the subclass owns the bitmap and the supplied HDC is live during the call.
    unsafe {
        if GetClientRect(body, &mut bounds) == 0 || bounds.right <= 0 || bounds.bottom <= 0 {
            return;
        }
        let saved = SaveDC(context);
        if saved == 0 {
            return;
        }
        let background =
            if uses_dark_controls(GetParent(body)) { DARK_BODY } else { GetSysColor(COLOR_WINDOW) };
        FillRect(context, &bounds, brush(context, background));
        if GetObjectW(bitmap, size_of::<BITMAP>() as i32, (&raw mut info).cast()) != 0
            && info.bmWidth > 0
            && info.bmHeight > 0
        {
            let width = f64::from(info.bmWidth);
            let height = f64::from(info.bmHeight);
            let scale =
                (f64::from(bounds.right) / width).min(f64::from(bounds.bottom) / height).min(1.0);
            let drawn_width = (width * scale).round().max(1.0) as i32;
            let drawn_height = (height * scale).round().max(1.0) as i32;
            let source = CreateCompatibleDC(context);
            if !source.is_null() {
                let previous = SelectObject(source, bitmap);
                if !previous.is_null() {
                    if SetStretchBltMode(context, HALFTONE) != 0 {
                        SetBrushOrgEx(context, 0, 0, null_mut());
                    }
                    StretchBlt(
                        context,
                        (bounds.right - drawn_width) / 2,
                        (bounds.bottom - drawn_height) / 2,
                        drawn_width,
                        drawn_height,
                        source,
                        0,
                        0,
                        info.bmWidth,
                        info.bmHeight,
                        SRCCOPY,
                    );
                    SelectObject(source, previous);
                }
                DeleteDC(source);
            }
        }
        RestoreDC(context, saved);
    }
}

fn text(path: &Path) -> Option<String> {
    let file = open_no_follow(std::fs::OpenOptions::new().read(true), path).ok()?;
    let mut bytes = Vec::new();
    file.take(TEXT_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    let shortened = bytes.len() as u64 > TEXT_LIMIT;
    let text = match bytes.as_slice() {
        [0xff, 0xfe, rest @ ..] | [0xfe, 0xff, rest @ ..] => {
            let little_endian = bytes[0] == 0xff;
            let (pairs, remainder) = rest.as_chunks::<2>();
            if !shortened && !remainder.is_empty() {
                return None;
            }
            let mut units: Vec<_> = pairs
                .iter()
                .map(|&pair| {
                    if little_endian { u16::from_le_bytes(pair) } else { u16::from_be_bytes(pair) }
                })
                .collect();
            if shortened && units.last().is_some_and(|unit| (0xd800..=0xdbff).contains(unit)) {
                units.pop();
            }
            String::from_utf16(&units).ok()?
        }
        bytes => {
            let utf8 = match std::str::from_utf8(bytes) {
                Ok(text) => text,
                Err(error) if shortened && error.error_len().is_none() => {
                    std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()?
                }
                Err(_) => return None,
            };
            utf8.strip_prefix('\u{feff}').unwrap_or(utf8).to_owned()
        }
    };
    if text.contains('\0') {
        return None;
    }
    let mut lines = text.replace("\r\n", "\n").replace('\n', "\r\n");
    if shortened {
        lines.push_str("\r\n…");
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, GetDC, GetObjectType, GetPixel, GetTextColor, HBRUSH, LOGFONTW,
        OBJ_BITMAP, ReleaseDC,
    };
    use windows_sys::Win32::UI::Controls::{EM_GETFIRSTVISIBLELINE, EM_GETSEL, EM_SETSEL};

    struct Fixture {
        window: HWND,
        path: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            Self::with_document("preview", "First line\nSecond line\n")
        }

        fn with_document(name: &str, text: &str) -> Self {
            let path = std::env::temp_dir().join(format!("{name}.{}", uuid::Uuid::new_v4()));
            std::fs::write(&path, text).unwrap();
            let mut probe = Self { window: null_mut(), path };
            probe.window = create_preview(vec![probe.path.clone(); 2], null_mut()).unwrap();
            probe
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // SAFETY: this fixture alone owns its native window.
            unsafe {
                if IsWindow(self.window) != 0 {
                    DestroyWindow(self.window);
                }
            }
            let _ = std::fs::remove_file(&self.path);
        }
    }

    fn rect(window: HWND) -> RECT {
        let mut frame = RECT::default();
        // SAFETY: `frame` is a valid output rectangle for the fixture's control.
        assert_ne!(unsafe { GetWindowRect(window, &mut frame) }, 0);
        frame
    }

    fn child_windows() -> (HWND, HWND, usize) {
        PREVIEW.with_borrow(|slot| {
            let preview = slot.as_ref().unwrap();
            (preview.next, preview.body, preview.index)
        })
    }

    fn caption(window: HWND) -> String {
        // SAFETY: this reads the fixture's control into a buffer sized for its text.
        unsafe {
            let mut text = vec![0; GetWindowTextLengthW(window).max(0) as usize + 1];
            let length = GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32);
            String::from_utf16_lossy(&text[..length.max(0) as usize])
        }
    }

    #[test]
    fn preview_follows_the_app_scheme_and_preserves_its_page_and_selection() {
        set_quick_look_scheme(Some(true));
        let probe = Fixture::new();
        let expected_dark = super::super::preferences::dark_controls(Some(true));
        assert_eq!(uses_dark_controls(probe.window), expected_dark);

        show_page(probe.window, 1);
        let page = child_windows();
        let (_, body, index) = page;
        assert_eq!(index, 1);
        // SAFETY: only the fixture's text control and queued theme messages are touched.
        unsafe {
            SendMessageW(body, EM_SETSEL, 1, 4);
            for preferred in [Some(false), None, Some(true)] {
                // A Windows handler can pump messages while the preview is checked out.
                let preview = preferred.is_none().then(|| take_window(probe.window).unwrap());
                set_quick_look_scheme(preferred);
                if let Some(preview) = preview {
                    store_preview(preview);
                }
                let mut message = MSG::default();
                assert_ne!(
                    PeekMessageW(
                        &mut message,
                        probe.window,
                        REFRESH_THEME,
                        REFRESH_THEME,
                        PM_REMOVE
                    ),
                    0
                );
                DispatchMessageW(&message);
                let expected_dark = super::super::preferences::dark_controls(preferred);
                assert_eq!(uses_dark_controls(probe.window), expected_dark);
                SendMessageW(probe.window, WM_SYSCOLORCHANGE, 0, 0);
                assert_eq!(uses_dark_controls(probe.window), expected_dark);
                assert_eq!(child_windows(), page);
                assert_eq!(SendMessageW(body, EM_GETSEL, 0, 0), 0x0004_0001);
            }
        }
        drop(probe);
        set_quick_look_scheme(None);
    }

    #[test]
    fn preview_switches_between_dark_controls_and_native_system_colours() {
        let probe = Fixture::new();
        let (next, body, _) = child_windows();
        apply_theme(probe.window, true);
        // SAFETY: the test only draws its native preview controls into its own memory DC.
        unsafe {
            let button_style = || GetWindowLongPtrW(next, GWL_STYLE) as u32 & BS_TYPEMASK as u32;
            let frame_theme = || {
                let mut dark = 0i32;
                let result = DwmGetWindowAttribute(
                    probe.window,
                    DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                    (&raw mut dark).cast(),
                    std::mem::size_of_val(&dark) as u32,
                );
                (result >= 0).then_some(dark)
            };
            assert_eq!(button_style(), BS_OWNERDRAW as u32);
            let dark_caption = frame_theme();
            let screen = GetDC(null_mut());
            let context = CreateCompatibleDC(screen);
            let image = CreateCompatibleBitmap(screen, 120, 40);
            ReleaseDC(null_mut(), screen);
            let old = SelectObject(context, image);

            SendMessageW(probe.window, WM_ERASEBKGND, context as WPARAM, 0);
            let toolbar = GetPixel(context, 0, 0);
            let bounds = RECT { right: 120, bottom: 40, ..Default::default() };
            let background =
                SendMessageW(probe.window, WM_CTLCOLORSTATIC, context as WPARAM, body as LPARAM);
            let foreground = GetTextColor(context);
            FillRect(context, &bounds, background as HBRUSH);
            let paper = GetPixel(context, 0, 0);
            let count = GetDlgItem(probe.window, PAGE_COUNT as i32);
            let background =
                SendMessageW(probe.window, WM_CTLCOLORSTATIC, context as WPARAM, count as LPARAM);
            FillRect(context, &bounds, background as HBRUSH);
            assert_eq!(GetPixel(context, 0, 0), toolbar);

            let item = DRAWITEMSTRUCT {
                CtlType: ODT_BUTTON,
                CtlID: NEXT as u32,
                itemState: ODS_SELECTED | ODS_FOCUS,
                hwndItem: next,
                hDC: context,
                rcItem: bounds,
                ..Default::default()
            };
            SendMessageW(probe.window, WM_DRAWITEM, NEXT, (&raw const item) as LPARAM);
            let focus = GetPixel(context, 0, 0);
            let pressed = GetPixel(context, 2, 2);

            SelectObject(context, old);
            DeleteObject(image);
            DeleteDC(context);
            apply_theme(probe.window, false);

            assert!(!uses_dark_controls(probe.window));
            assert_eq!(button_style(), BS_PUSHBUTTON as u32);
            if let Some(dark_caption) = dark_caption {
                assert_eq!(dark_caption, 1);
                assert_eq!(frame_theme(), Some(0));
            }
            assert_eq!((toolbar, paper, foreground), (DARK_SURFACE, DARK_BODY, DARK_TEXT));
            assert_eq!((focus, pressed), (0xe9b77f, 0x484848));
        }
    }

    #[test]
    fn the_native_preview_resizes_its_controls_and_font_at_each_dpi() {
        let probe = Fixture::new();
        let (next, body, _) = child_windows();
        let mut font_sizes = Vec::new();
        for dpi in [96, 144, 192] {
            let frame = RECT {
                left: 80,
                top: 60,
                right: 80 + scaled(WIDTH, dpi),
                bottom: 60 + scaled(HEIGHT, dpi),
            };
            // SAFETY: use a test-owned window and a frame kept alive during SendMessageW.
            unsafe {
                SendMessageW(
                    probe.window,
                    WM_DPICHANGED,
                    (dpi | (dpi << 16)) as usize,
                    (&frame as *const RECT) as LPARAM,
                );
                let actual = rect(probe.window);
                assert_eq!(
                    (actual.left, actual.top, actual.right, actual.bottom),
                    (frame.left, frame.top, frame.right, frame.bottom)
                );
                let next_rect = rect(next);
                let body_rect = rect(body);
                assert_eq!(next_rect.right - next_rect.left, scaled(84, dpi));
                assert_eq!(next_rect.bottom - next_rect.top, scaled(24, dpi));
                assert_eq!(body_rect.top - next_rect.top, scaled(BAR_HEIGHT, dpi) - scaled(5, dpi));
                let handle = SendMessageW(body, WM_GETFONT, 0, 0);
                let mut font = LOGFONTW::default();
                let size = std::mem::size_of::<LOGFONTW>() as i32;
                assert_eq!(
                    GetObjectW(handle as _, size, (&mut font as *mut LOGFONTW).cast()),
                    size
                );
                font_sizes.push(font.lfHeight.abs());
            }
        }
        assert!(font_sizes.windows(2).all(|sizes| sizes[0] < sizes[1]), "{font_sizes:?}");
    }

    #[test]
    fn image_preview_shows_all_corners_and_centers_the_image_at_each_dpi() {
        let colors = [0x0000ff, 0x00ff00, 0xff0000, 0x00ffff];
        for (width, height) in [(800, 400), (400, 800), (32, 16)] {
            let probe = Fixture::new();
            let mut preview = take_window(probe.window).unwrap();
            // SAFETY: this test draws only into its own preview and compatible memory DCs.
            unsafe {
                let screen = GetDC(null_mut());
                let canvas = CreateCompatibleDC(screen);
                let rendered = CreateCompatibleBitmap(screen, 720, 600);
                let bitmap = CreateCompatibleBitmap(screen, width, height);
                ReleaseDC(null_mut(), screen);
                assert!(!canvas.is_null() && !rendered.is_null() && !bitmap.is_null());
                let original = SelectObject(canvas, bitmap);
                for (i, color) in colors.into_iter().enumerate() {
                    let left = (i % 2) as i32 * (width / 2);
                    let top = (i / 2) as i32 * (height / 2);
                    let quadrant =
                        RECT { left, top, right: left + width / 2, bottom: top + height / 2 };
                    FillRect(canvas, &quadrant, brush(canvas, color));
                }
                SelectObject(canvas, rendered);

                DestroyWindow(preview.body);
                let body = child(probe.window, "STATIC", "", WS_CLIPCHILDREN, 0);
                assert!(install_thumbnail(body, bitmap));
                assert_eq!(GetObjectType(bitmap), OBJ_BITMAP as u32);
                preview.body = body;
                preview.content = Some(Content::Bitmap);
                preview.layout();
                store_preview(preview);

                for dpi in [96, 144, 192] {
                    apply_theme(probe.window, dpi != 144);
                    let frame = RECT {
                        left: 80,
                        top: 60,
                        right: 80 + scaled(300, dpi),
                        bottom: 60 + scaled(256, dpi),
                    };
                    SendMessageW(
                        probe.window,
                        WM_DPICHANGED,
                        (dpi | (dpi << 16)) as usize,
                        (&raw const frame) as LPARAM,
                    );
                    let mut area = RECT::default();
                    assert_ne!(GetClientRect(body, &mut area), 0);
                    let (drawn_width, drawn_height) =
                        if width <= area.right && height <= area.bottom {
                            (width, height)
                        } else if width > height {
                            (area.right, (area.right + 1) / 2)
                        } else {
                            ((area.bottom + 1) / 2, area.bottom)
                        };
                    let x = (area.right - drawn_width) / 2;
                    let y = (area.bottom - drawn_height) / 2;
                    SendMessageW(body, WM_PRINTCLIENT, canvas as WPARAM, PRF_CLIENT as LPARAM);
                    let last_x = x + drawn_width - 1;
                    let last_y = y + drawn_height - 1;
                    assert_eq!(
                        [(x, y), (last_x, y), (x, last_y), (last_x, last_y)]
                            .map(|(x, y)| GetPixel(canvas, x, y)),
                        colors,
                        "{width} × {height} at {dpi} DPI",
                    );
                    let margin = if dpi == 144 { GetSysColor(COLOR_WINDOW) } else { DARK_BODY };
                    assert_eq!(GetPixel(canvas, 0, 0), margin);
                    assert_eq!(GetPixel(canvas, area.right - 1, area.bottom - 1), margin);
                }
                SelectObject(canvas, original);
                DeleteObject(rendered);
                DeleteDC(canvas);
                show_page(probe.window, 1);
                assert_eq!(GetObjectType(bitmap), 0, "changing page releases the old thumbnail");
            }
        }
    }

    #[test]
    fn a_narrow_preview_keeps_the_page_count_and_both_buttons_in_view() {
        let probe = Fixture::with_document(&"日志 & Preview ".repeat(9), "first\nsecond\n");
        let original = probe.path.file_name().unwrap().to_string_lossy();
        // SAFETY: all controls and DPI-change messages are confined to this fixture.
        unsafe {
            let previous = GetDlgItem(probe.window, PREVIOUS as i32);
            let count = GetDlgItem(probe.window, PAGE_COUNT as i32);
            let next = GetDlgItem(probe.window, NEXT as i32);
            let (_, body, _) = child_windows();
            assert_eq!(caption(probe.window), original);
            assert_eq!(caption(count), "1 / 2");
            for dpi in [96, 144, 192] {
                let frame = RECT {
                    left: 80,
                    top: 60,
                    right: 80 + scaled(246, dpi),
                    bottom: 60 + scaled(320, dpi),
                };
                SendMessageW(
                    probe.window,
                    WM_DPICHANGED,
                    (dpi | (dpi << 16)) as usize,
                    (&raw const frame) as LPARAM,
                );
                let body_bounds = rect(body);
                let mut right = body_bounds.left;
                for control in [previous, count, next] {
                    let area = rect(control);
                    assert!(area.left >= right && area.right > area.left);
                    assert!(area.right <= body_bounds.right && area.bottom <= body_bounds.top);
                    right = area.right;
                }
                assert!(IsWindowEnabled(previous) == 0 && IsWindowEnabled(next) != 0);
                let margins = SendMessageW(body, EM_GETMARGINS, 0, 0) as u32;
                assert_eq!(margins & 0xffff, scaled(12, dpi) as u32);
                assert_eq!(margins >> 16, scaled(12, dpi) as u32);
            }
            show_page(probe.window, 1);
            assert_eq!(caption(probe.window), original);
            assert_eq!(caption(count), "2 / 2");
            assert!(IsWindowEnabled(previous) != 0 && IsWindowEnabled(next) == 0);
        }
    }

    #[test]
    fn long_text_scrolls_from_the_preview_and_navigation_buttons() {
        let probe =
            Fixture::with_document("preview", &"A line of text in the preview\n".repeat(300));
        let (next, body, _) = child_windows();
        // SAFETY: key and selection messages are only sent to the test preview.
        unsafe {
            let top = || SendMessageW(body, EM_GETFIRSTVISIBLELINE, 0, 0);
            SendMessageW(body, EM_SETSEL, 1, 4);
            assert_eq!(top(), 0);
            SendMessageW(probe.window, WM_KEYDOWN, VK_NEXT as usize, 0);
            let page = top();
            assert!(page > 0);
            apply_theme(probe.window, !uses_dark_controls(probe.window));
            assert_eq!(top(), page);
            SendMessageW(next, WM_KEYDOWN, VK_DOWN as usize, 0);
            assert_eq!(top(), page + 1);
            SendMessageW(next, WM_KEYDOWN, VK_END as usize, 0);
            assert!(top() > page);
            SendMessageW(probe.window, WM_KEYDOWN, VK_HOME as usize, 0);
            assert_eq!(top(), 0);
            assert_eq!(child_windows().2, 0);
            assert_eq!(SendMessageW(body, EM_GETSEL, 0, 0), 0x0004_0001);
        }
    }

    #[test]
    fn native_preview_controls_forward_navigation_and_escape() {
        let probe = Fixture::new();
        let (next, body, _) = child_windows();
        let dispatch = |kind| {
            let mut message = MSG::default();
            // SAFETY: dispatch only messages directed to the test-owned window on this thread.
            unsafe {
                if PeekMessageW(&mut message, probe.window, kind, kind, PM_REMOVE) == 0 {
                    return false;
                }
                DispatchMessageW(&message);
                true
            }
        };
        // SAFETY: only the fixture's own controls receive these messages.
        unsafe {
            SendMessageW(body, WM_KEYDOWN, VK_RIGHT as usize, 0);
            assert!(!dispatch(STEP), "an arrow in text belongs to the text control");
            SendMessageW(next, WM_KEYDOWN, VK_RIGHT as usize, 0);
            assert!(dispatch(STEP));
            let (_, body, index) = child_windows();
            assert_eq!(index, 1);
            SendMessageW(body, WM_KEYDOWN, VK_ESCAPE as usize, 0);
            assert!(dispatch(WM_CLOSE));
            assert_eq!(IsWindow(probe.window), 0);
        }
    }

    #[test]
    fn a_single_file_uses_the_full_preview_and_space_closes_it_from_the_text() {
        let probe = Fixture::new();
        let original = probe.path.display().to_string();
        let multiple = [original.clone(), original.clone()];
        let single = [original];
        let (next, _, _) = child_windows();
        // SAFETY: all queried controls and dispatched messages belong to the fixture.
        unsafe {
            let shown = |control| GetWindowLongPtrW(control, GWL_STYLE) as u32 & WS_VISIBLE != 0;
            assert!(shown(next));
            assert!(replace_quick_look(&multiple, &single));
            assert!(!shown(next));
            let (_, body, _) = child_windows();
            let mut title = [0; 128];
            let length = GetWindowTextW(probe.window, title.as_mut_ptr(), title.len() as i32);
            assert_eq!(&title[..=length as usize], wide(probe.path.file_name().unwrap()));
            let mut client = RECT::default();
            assert_ne!(GetClientRect(probe.window, &mut client), 0);
            let frame = rect(body);
            assert_eq!(frame.bottom - frame.top, client.bottom);

            assert!(replace_quick_look(&single, &multiple));
            assert!(shown(next));
            let (_, body, _) = child_windows();
            let frame = rect(body);
            assert!(frame.bottom - frame.top < client.bottom);
            SendMessageW(body, WM_KEYDOWN, VK_SPACE as usize, 0);
            let mut close = MSG::default();
            assert_ne!(PeekMessageW(&mut close, probe.window, WM_CLOSE, WM_CLOSE, PM_REMOVE), 0);
            DispatchMessageW(&close);
            assert_eq!(IsWindow(probe.window), 0);
        }
    }

    #[test]
    fn a_preview_opened_during_rendering_replaces_the_old_window() {
        let older = Fixture::new();
        let rendering = take_window(older.window).unwrap();
        let newer = Fixture::new();
        store_preview(rendering);

        // SAFETY: both handles came from this test's native fixtures.
        assert_eq!(unsafe { IsWindow(older.window) }, 0);
        assert_ne!(unsafe { IsWindow(newer.window) }, 0);
        assert_eq!(PREVIEW.with_borrow(|slot| slot.as_ref().unwrap().window), newer.window);
    }

    #[test]
    fn a_completed_download_updates_only_its_open_loading_preview() {
        let probe = Fixture::new();
        let loading = vec![probe.path.display().to_string(); 2];
        let finished = vec![probe.path.with_extension("downloaded").display().to_string(); 2];
        show_page(probe.window, 1);
        assert!(replace_quick_look(&loading, &finished));
        PREVIEW.with_borrow(|slot| {
            let preview = slot.as_ref().unwrap();
            assert_eq!(preview.index, 1);
            assert_eq!(preview.paths, finished.iter().map(PathBuf::from).collect::<Vec<_>>());
        });

        assert!(replace_quick_look(&loading, &[]));
        assert_eq!(child_windows().2, 1);
        assert!(quick_look(&[]));
        assert!(replace_quick_look(&finished, &loading));
        assert!(PREVIEW.with_borrow(Option::is_none));
    }
}
