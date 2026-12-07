//! Presents the shared Dialog as an owned Win32 dialog.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ptr::{null, null_mut};

use cordis_desktop_core::dialog::{Dialog, FieldKind, Reply, Role};
use cordis_desktop_core::quick::Preferences;
use tokio::sync::oneshot;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_TEXT_COLOR, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, HDC, InvalidateRect, MONITOR_DEFAULTTONEAREST, MonitorFromWindow,
    PAINTSTRUCT, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RedrawWindow, SetBkColor,
    SetTextColor,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemServices::SS_NOPREFIX;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, IsWindowEnabled, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN, VK_SHIFT, VK_TAB,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BM_GETSTATE, BM_SETSTATE, BM_SETSTYLE, BN_CLICKED, BS_DEFPUSHBUTTON, BS_PUSHBUTTON,
    BS_TYPEMASK, BST_PUSHED, DLGC_WANTALLKEYS, DLGC_WANTCHARS, DLGC_WANTTAB, DLGTEMPLATE,
    DM_SETDEFID, DS_CENTER, DS_MODALFRAME, DS_SETFONT, DialogBoxIndirectParamW, ES_AUTOHSCROLL,
    ES_AUTOVSCROLL, ES_MULTILINE, ES_PASSWORD, ES_READONLY, EndDialog, GWL_STYLE, GetClientRect,
    GetDlgItem, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, IDCANCEL,
    IDOK, MSG, MapDialogRect, PostMessageW, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLORDLG,
    WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_DPICHANGED, WM_ENABLE, WM_ERASEBKGND, WM_EXITSIZEMOVE,
    WM_GETDLGCODE, WM_INITDIALOG, WM_KEYDOWN, WM_KILLFOCUS, WM_NCDESTROY, WM_NEXTDLGCTL, WM_PAINT,
    WM_PRINTCLIENT, WM_SETFOCUS, WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_SYSKEYDOWN,
    WM_THEMECHANGED, WS_BORDER, WS_CAPTION, WS_CHILD, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL,
};
use zeroize::{Zeroize, Zeroizing};

use super::theme::{ButtonState, DARK_SURFACE, DARK_TEXT, brush, draw_button};
use super::{hwnd, wide};
use crate::commands::Slots;

const SHOW_DIALOG: u32 = WM_APP + 0x134;
const DISMISS_DIALOG: u32 = WM_APP + 0x135;
const FIT_DIALOG: u32 = WM_APP + 0x138;
const MESSAGE: u16 = 90;
const DETAIL: u16 = 91;
const FIRST_ACTION: u16 = 100;
const FIRST_FIELD: u16 = 1024;
const FIRST_LABEL: u16 = 2048;
// DWLP_USER follows the dialog's result and callback pointer.
const USER: i32 = (std::mem::size_of::<LRESULT>() * 2) as i32;
const WIDTH: u16 = 300;
const INSET: u16 = 9;

struct Question {
    dialog: Dialog,
    answer: oneshot::Sender<Option<Reply>>,
    confirmation: Option<Confirmation>,
}

struct Confirmation {
    action: usize,
    bindings: Slots,
}

#[derive(Default)]
struct Questions {
    pending: VecDeque<Question>,
    showing: bool,
    active: Option<HWND>,
}

thread_local! {
    static QUESTIONS: RefCell<HashMap<HWND, Questions>> = RefCell::default();
}

pub fn ask(window: &gpui::Window, dialog: &Dialog) -> oneshot::Receiver<Option<Reply>> {
    enqueue(window, dialog, None)
}

pub(crate) fn ask_with_confirmation(
    window: &gpui::Window,
    dialog: &Dialog,
    bindings: Slots,
) -> oneshot::Receiver<Option<Reply>> {
    let confirmation = dialog
        .actions
        .iter()
        .position(|action| action.role == Role::Destructive)
        .filter(|_| bindings.iter().any(Option::is_some))
        .map(|action| Confirmation { action, bindings });
    enqueue(window, dialog, confirmation)
}

fn enqueue(
    window: &gpui::Window,
    dialog: &Dialog,
    confirmation: Option<Confirmation>,
) -> oneshot::Receiver<Option<Reply>> {
    let (answer, receiver) = oneshot::channel();
    let Some(owner) = hwnd(window) else {
        let _ = answer.send(None);
        return receiver;
    };
    // SAFETY: GPUI owns the HWND on this thread. Posting defers the modal
    // message loop until GPUI's current update has finished.
    unsafe {
        if SetWindowSubclass(owner, Some(owner_proc), 0, 0) == 0 {
            let _ = answer.send(None);
            return receiver;
        }
        QUESTIONS.with_borrow_mut(|windows| {
            let questions = windows.entry(owner).or_default();
            questions.pending.push_back(Question { dialog: dialog.clone(), answer, confirmation });
            if PostMessageW(owner, SHOW_DIALOG, 0, 0) == 0
                && let Some(question) = questions.pending.pop_back()
            {
                let _ = question.answer.send(None);
            }
        });
    }
    receiver
}

pub fn dismiss(window: &gpui::Window) {
    let Some(owner) = hwnd(window) else { return };
    let active = QUESTIONS.with_borrow_mut(|windows| {
        let questions = windows.get_mut(&owner)?;
        if !questions.showing
            && let Some(question) = questions.pending.pop_front()
        {
            let _ = question.answer.send(None);
        }
        questions.active
    });
    if let Some(dialog) = active {
        // SAFETY: this dialog belongs to the current thread and is still active.
        unsafe { PostMessageW(dialog, DISMISS_DIALOG, 0, 0) };
    }
}

unsafe extern "system" fn owner_proc(
    owner: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if message == SHOW_DIALOG {
        show_next(owner);
        return 0;
    }
    // SAFETY: pass the original event along the HWND's subclass chain.
    unsafe {
        if message == WM_NCDESTROY {
            QUESTIONS.with_borrow_mut(|windows| windows.remove(&owner));
            RemoveWindowSubclass(owner, Some(owner_proc), 0);
        }
        DefSubclassProc(owner, message, wparam, lparam)
    }
}

fn show_next(owner: HWND) {
    let question = QUESTIONS.with_borrow_mut(|windows| {
        let questions = windows.get_mut(&owner)?;
        if questions.showing {
            return None;
        }
        let question = questions.pending.pop_front()?;
        questions.showing = true;
        Some(question)
    });
    let Some(question) = question else { return };
    let mut shown = Shown::new(owner, question.dialog, question.confirmation);
    shown.prefer_dark = Preferences::load().terminal.scheme.forced();
    if let Some(template) = template(&shown.dialog) {
        // SAFETY: the aligned template and Shown live through the modal call.
        // The modal callback is the only code that accesses Shown in that time.
        unsafe {
            DialogBoxIndirectParamW(
                GetModuleHandleW(null()),
                template.as_ptr().cast::<DLGTEMPLATE>(),
                owner,
                Some(dialog_proc),
                (&raw mut shown) as LPARAM,
            );
        }
    }
    let more = QUESTIONS.with_borrow_mut(|windows| {
        let Some(questions) = windows.get_mut(&owner) else { return false };
        questions.showing = false;
        questions.active = None;
        !questions.pending.is_empty()
    });
    let _ = question.answer.send(shown.reply.take());
    if more {
        // SAFETY: the owner still has a queue, which is removed on destruction.
        unsafe { PostMessageW(owner, SHOW_DIALOG, 0, 0) };
    }
}

struct Shown {
    owner: HWND,
    dialog: Dialog,
    reply: Option<Reply>,
    confirmation: Option<Confirmation>,
    prefer_dark: Option<bool>,
    dark: Cell<bool>,
}

impl Shown {
    fn new(owner: HWND, dialog: Dialog, confirmation: Option<Confirmation>) -> Self {
        Self { owner, dialog, reply: None, confirmation, prefer_dark: None, dark: Cell::new(false) }
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        for field in &mut self.dialog.fields {
            field.initial.zeroize();
        }
    }
}

unsafe extern "system" fn dialog_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    // SAFETY: WM_INITDIALOG supplies our live Shown pointer. Later messages
    // access that pointer only while the same modal dialog is running.
    unsafe {
        if message == WM_INITDIALOG {
            SetWindowLongPtrW(hwnd, USER, lparam);
            let shown = &*(lparam as *const Shown);
            QUESTIONS.with_borrow_mut(|windows| {
                if let Some(questions) = windows.get_mut(&shown.owner) {
                    questions.active = Some(hwnd);
                }
            });
            let title = wide(&shown.dialog.title);
            SetWindowTextW(hwnd, title.as_ptr());
            fit_on_monitor(hwnd, shown.owner, &shown.dialog);
            for index in 0..shown.dialog.actions.len() {
                let button = GetDlgItem(hwnd, i32::from(FIRST_ACTION) + index as i32);
                if !button.is_null() {
                    SetWindowSubclass(button, Some(button_proc), 0, hwnd as usize);
                }
            }
            apply_theme(hwnd, shown, super::preferences::dark_controls(shown.prefer_dark));
            for id in [MESSAGE, DETAIL] {
                let control = GetDlgItem(hwnd, i32::from(id));
                if !control.is_null() {
                    SetWindowSubclass(control, Some(readonly_proc), 0, 0);
                }
            }
            if shown.confirmation.is_some() {
                let actions =
                    (0..shown.dialog.actions.len()).map(|index| FIRST_ACTION + index as u16);
                let fields = (0..shown.dialog.fields.len()).map(|index| FIRST_FIELD + index as u16);
                for id in [MESSAGE, DETAIL].into_iter().chain(fields).chain(actions) {
                    let control = GetDlgItem(hwnd, i32::from(id));
                    if !control.is_null() {
                        SetWindowSubclass(control, Some(confirmation_proc), 0, hwnd as usize);
                    }
                }
            }
            let default = default_button(&shown.dialog);
            if let Some(action) = default {
                SendMessageW(hwnd, DM_SETDEFID, usize::from(FIRST_ACTION) + action, 0);
            }
            let initial = if !shown.dialog.fields.is_empty() {
                Some(FIRST_FIELD)
            } else {
                default
                    .or_else(|| shown.dialog.cancel_action())
                    .map(|index| FIRST_ACTION + index as u16)
            };
            if let Some(id) = initial {
                let target = GetDlgItem(hwnd, i32::from(id));
                if !target.is_null() {
                    SendMessageW(hwnd, WM_NEXTDLGCTL, target as WPARAM, 1);
                    return 0;
                }
            }
            return 1;
        }
        let state = GetWindowLongPtrW(hwnd, USER) as *mut Shown;
        let Some(shown) = state.as_ref() else {
            return 0;
        };
        if matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN)
            && let Some(action) = confirmation_action(shown, wparam)
        {
            return confirm_shortcut(hwnd, action, lparam);
        }
        let choice = match message {
            WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
                apply_theme(hwnd, shown, super::preferences::dark_controls(shown.prefer_dark));
                return 0;
            }
            WM_CTLCOLORDLG | WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT if shown.dark.get() => {
                let context = wparam as HDC;
                let surface = if message == WM_CTLCOLOREDIT { 0x303030 } else { DARK_SURFACE };
                SetBkColor(context, surface);
                SetTextColor(context, DARK_TEXT);
                return brush(context, surface) as LRESULT;
            }
            WM_DPICHANGED | WM_EXITSIZEMOVE => {
                // Allow Win32 to finish its DPI layout before fitting the new work area.
                PostMessageW(hwnd, FIT_DIALOG, 0, 0);
                return 0;
            }
            FIT_DIALOG => {
                fit_on_monitor(hwnd, hwnd, &shown.dialog);
                return 1;
            }
            DISMISS_DIALOG => {
                EndDialog(hwnd, 0);
                return 1;
            }
            WM_CLOSE => shown.dialog.cancel_action(),
            WM_COMMAND => match i32::from(wparam as u16) {
                IDOK => {
                    let Some(action) = default_button(&shown.dialog) else { return 1 };
                    Some(action)
                }
                IDCANCEL => shown.dialog.cancel_action(),
                id if (wparam >> 16) as u16 == BN_CLICKED as u16
                    && (i32::from(FIRST_ACTION)..i32::from(FIRST_FIELD)).contains(&id) =>
                {
                    let index = (id - i32::from(FIRST_ACTION)) as usize;
                    if shown.dialog.actions.get(index).is_none() {
                        return 0;
                    }
                    Some(index)
                }
                _ => return 0,
            },
            _ => return 0,
        };
        let reply = choice.map(|action| Reply {
            action,
            values: (0..shown.dialog.fields.len())
                .map(|index| field_value(hwnd, FIRST_FIELD + index as u16))
                .collect(),
        });
        (*state).reply = reply;
        EndDialog(hwnd, 1);
        1
    }
}

fn apply_theme(hwnd: HWND, shown: &Shown, dark: bool) {
    if shown.dark.replace(dark) == dark {
        return;
    }
    let colors = [(DWMWA_CAPTION_COLOR, DARK_SURFACE), (DWMWA_TEXT_COLOR, DARK_TEXT)];
    // SAFETY: the dialog is live and DWM copies the caption colors.
    unsafe {
        for (attribute, color) in colors {
            let value = if dark { color } else { DWMWA_COLOR_DEFAULT };
            DwmSetWindowAttribute(
                hwnd,
                attribute as u32,
                (&raw const value).cast(),
                std::mem::size_of_val(&value) as u32,
            );
        }
        RedrawWindow(
            hwnd,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN,
        );
    }
}

unsafe extern "system" fn button_proc(
    button: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    dialog: usize,
) -> LRESULT {
    // SAFETY: the subclass belongs to the dialog's own push button.
    unsafe {
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(button, Some(button_proc), id);
        } else if let Some(shown) =
            (GetWindowLongPtrW(dialog as HWND, USER) as *const Shown).as_ref()
            && shown.dark.get()
        {
            match message {
                WM_PAINT => {
                    let mut paint = PAINTSTRUCT::default();
                    let context = BeginPaint(button, &mut paint);
                    paint_button(button, context);
                    EndPaint(button, &paint);
                    return 0;
                }
                WM_PRINTCLIENT => {
                    paint_button(button, wparam as HDC);
                    return 0;
                }
                WM_ERASEBKGND => return 1,
                WM_SETFOCUS | WM_KILLFOCUS | WM_ENABLE | BM_SETSTATE | BM_SETSTYLE => {
                    let result = DefSubclassProc(button, message, wparam, lparam);
                    InvalidateRect(button, null(), 0);
                    return result;
                }
                _ => {}
            }
        }
        DefSubclassProc(button, message, wparam, lparam)
    }
}

fn paint_button(button: HWND, context: HDC) {
    let mut bounds = RECT::default();
    // SAFETY: these getters query the button on its own thread. The dialog
    // manager sets its normal default style as focus moves between controls.
    unsafe {
        if context.is_null() || GetClientRect(button, &mut bounds) == 0 {
            return;
        }
        let style = GetWindowLongPtrW(button, GWL_STYLE) as i32;
        let state = SendMessageW(button, BM_GETSTATE, 0, 0) as u32;
        draw_button(
            button,
            context,
            bounds,
            ButtonState {
                focused: GetFocus() == button,
                default: style & BS_TYPEMASK == BS_DEFPUSHBUTTON,
                pressed: state & BST_PUSHED != 0,
                disabled: IsWindowEnabled(button) == 0,
            },
        );
    }
}

unsafe extern "system" fn confirmation_proc(
    control: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    dialog: usize,
) -> LRESULT {
    let dialog = dialog as HWND;
    // SAFETY: this subclass is scoped to a live modal dialog's own controls.
    unsafe {
        if matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN | WM_GETDLGCODE)
            && let Some(shown) = (GetWindowLongPtrW(dialog, USER) as *const Shown).as_ref()
        {
            if matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN)
                && let Some(action) = confirmation_action(shown, wparam)
            {
                return confirm_shortcut(dialog, action, lparam);
            }
            if message == WM_GETDLGCODE
                && lparam != 0
                && let key = &*(lparam as *const MSG)
                && matches!(key.message, WM_KEYDOWN | WM_SYSKEYDOWN)
                && confirmation_action(shown, key.wParam).is_some()
            {
                return DefSubclassProc(control, message, wparam, lparam)
                    | DLGC_WANTALLKEYS as LRESULT;
            }
        }
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(control, Some(confirmation_proc), id);
        }
        DefSubclassProc(control, message, wparam, lparam)
    }
}

fn confirmation_action(shown: &Shown, key: WPARAM) -> Option<usize> {
    let confirmation = shown.confirmation.as_ref()?;
    // SAFETY: GetKeyState reads the modifier state of this dialog's message queue.
    let down = |key| unsafe { GetKeyState(i32::from(key)) < 0 };
    let modifiers = [
        (down(VK_CONTROL), MOD_CONTROL),
        (down(VK_MENU), MOD_ALT),
        (down(VK_SHIFT), MOD_SHIFT),
        (down(VK_LWIN) || down(VK_RWIN), MOD_WIN),
    ];
    let modifiers =
        modifiers.into_iter().filter_map(|(down, mask)| down.then_some(mask)).sum::<u32>();
    confirmation
        .bindings
        .iter()
        .flatten()
        .any(|binding| {
            super::quick::hotkey(binding)
                .is_some_and(|(vk, mask)| vk as WPARAM == key && mask & !MOD_NOREPEAT == modifiers)
        })
        .then_some(confirmation.action)
}

fn confirm_shortcut(hwnd: HWND, action: usize, key_flags: LPARAM) -> LRESULT {
    if key_flags & (1 << 30) == 0 {
        // SAFETY: this is the dialog's own declared action. Post the command
        // so the dialog closes after dispatch leaves the focused control.
        unsafe { PostMessageW(hwnd, WM_COMMAND, usize::from(FIRST_ACTION) + action, 0) };
    }
    1
}

unsafe extern "system" fn readonly_proc(
    control: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: this subclass is installed only on the dialog's read-only edits.
    unsafe {
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(control, Some(readonly_proc), id);
        }
        let flags = DefSubclassProc(control, message, wparam, lparam);
        if message == WM_GETDLGCODE && matches!(wparam as u16, VK_TAB | VK_RETURN | VK_ESCAPE) {
            // The multiline edit handles reading and copying; the dialog owns these keys.
            return flags & !((DLGC_WANTALLKEYS | DLGC_WANTCHARS | DLGC_WANTTAB) as LRESULT);
        }
        flags
    }
}

fn default_button(dialog: &Dialog) -> Option<usize> {
    dialog.default_action().or_else(|| {
        (dialog.actions.len() == 1 && dialog.actions[0].role == Role::Cancel).then_some(0)
    })
}

fn field_value(dialog: HWND, id: u16) -> String {
    // SAFETY: the control is a child HWND of the live dialog. The buffer
    // has room for the terminator and is erased after copying the reply.
    unsafe {
        let field = GetDlgItem(dialog, i32::from(id));
        let mut text = Zeroizing::new(vec![0; GetWindowTextLengthW(field).max(0) as usize + 1]);
        let read = GetWindowTextW(field, text.as_mut_ptr(), text.len() as i32);
        String::from_utf16_lossy(&text[..read.max(0) as usize])
    }
}

fn fit_on_monitor(window: HWND, reference: HWND, dialog: &Dialog) {
    let reference = if reference.is_null() { window } else { reference };
    // SAFETY: the dialog and its owner are HWNDs on this thread.
    let monitor = unsafe { MonitorFromWindow(reference, MONITOR_DEFAULTTONEAREST) };
    if let Some(work) = super::placement::monitor_work_area(monitor) {
        fit_dialog(window, dialog, work);
    }
}

fn fit_dialog(window: HWND, dialog: &Dialog, work: RECT) {
    let mut outer = RECT::default();
    let mut client = RECT::default();
    let mut units = RECT { right: 4, bottom: 8, ..Default::default() };
    // SAFETY: the native dialog is initialized with its font and controls.
    unsafe {
        if GetWindowRect(window, &mut outer) == 0
            || GetClientRect(window, &mut client) == 0
            || MapDialogRect(window, &mut units) == 0
            || units.right <= 0
            || units.bottom <= 0
        {
            return;
        }
        let frame_width = (outer.right - outer.left - client.right).max(0);
        let frame_height = (outer.bottom - outer.top - client.bottom).max(0);
        let available_width = work.right - work.left - frame_width;
        let available_height = work.bottom - work.top - frame_height;
        let width = (available_width * 4 / units.right).clamp(64, i32::from(WIDTH)) as u16;
        let max_height = (available_height * 8 / units.bottom).clamp(0, i32::from(i16::MAX)) as u16;
        let height = arrange(dialog, width, max_height, |item| {
            let [x, y, width, height] = item.frame.map(i32::from);
            let mut size = RECT { left: x, top: y, right: width, bottom: height };
            let control = GetDlgItem(window, i32::from(item.id));
            if !control.is_null() && MapDialogRect(window, &mut size) != 0 {
                SetWindowPos(
                    control,
                    null_mut(),
                    size.left,
                    size.top,
                    size.right,
                    size.bottom,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
        });
        let mut size =
            RECT { right: i32::from(width), bottom: i32::from(height), ..Default::default() };
        if MapDialogRect(window, &mut size) != 0 {
            let width = size.right + frame_width;
            let height = size.bottom + frame_height;
            let x = outer.left.clamp(work.left, (work.right - width).max(work.left));
            let y = outer.top.clamp(work.top, (work.bottom - height).max(work.top));
            SetWindowPos(window, null_mut(), x, y, width, height, SWP_NOACTIVATE | SWP_NOZORDER);
        }
    }
}

/// A standard Unicode dialog template. Every item starts at a DWORD
/// boundary, and the final allocation is aligned for DialogBoxIndirectParamW.
fn template(dialog: &Dialog) -> Option<Zeroizing<Vec<u32>>> {
    if dialog.actions.len() >= usize::from(FIRST_FIELD - FIRST_ACTION) || dialog.fields.len() >= 750
    {
        return None;
    }
    let style = WS_POPUP
        | WS_CAPTION
        | WS_SYSMENU
        | DS_MODALFRAME as u32
        | DS_CENTER as u32
        | DS_SETFONT as u32;
    let mut words = vec![style as u16, (style >> 16) as u16, 0, 0, 0, 0, 0, WIDTH, 0];
    words.extend([0, 0, 0, 9]);
    words.extend(wide("Segoe UI"));
    let mut layout = Layout { words: Zeroizing::new(words), count: 0 };
    let height = arrange(dialog, WIDTH, u16::MAX, |item| layout.item(item));
    layout.words[4] = layout.count;
    layout.words[8] = i16::try_from(height).ok()? as u16;
    Some(Zeroizing::new(
        layout
            .words
            .chunks(2)
            .map(|pair| u32::from(pair[0]) | (u32::from(*pair.get(1).unwrap_or(&0)) << 16))
            .collect(),
    ))
}

struct Item<'a> {
    class: u16,
    id: u16,
    frame: [u16; 4],
    style: u32,
    text: &'a str,
}

fn arrange(dialog: &Dialog, width: u16, max_height: u16, mut place: impl FnMut(Item<'_>)) -> u16 {
    const MIN_TEXT: u16 = 14;
    const TEXT_GAP: u16 = 5;
    const FIELD_STEP: u16 = 31;
    const BUTTON_HEIGHT: u16 = 15;
    const BUTTON_STEP: u16 = 19;

    let inner_width = width - 2 * INSET;
    let default = default_button(dialog);
    let mut right = width - INSET;
    let mut button_offset = 0;
    let mut button_rows = Vec::new();
    for (index, action) in dialog.actions.iter().enumerate().rev() {
        let button_width =
            (action.title.chars().count() * 5 + 14).clamp(46, usize::from(inner_width)) as u16;
        if right < button_width + INSET {
            right = width - INSET;
            button_offset += BUTTON_STEP;
        }
        right -= button_width;
        button_rows.push((index, right, button_offset, button_width));
        right = right.saturating_sub(5);
    }
    let columns = usize::from(inner_width) * 65 / usize::from(WIDTH - 2 * INSET);
    let text_sections =
        [(MESSAGE, dialog.message.as_deref(), 56), (DETAIL, dialog.detail.as_deref(), 90)];
    let text_sections = text_sections.map(|(id, text, limit)| {
        let text = text.filter(|text| !text.is_empty())?;
        let lines: usize =
            text.lines().map(|line| line.chars().count().max(1).div_ceil(columns)).sum();
        let height =
            (lines.saturating_mul(10).saturating_add(4)).clamp(usize::from(MIN_TEXT), limit) as u16;
        Some((id, text, height - MIN_TEXT))
    });
    let fixed_height = 2 * INSET
        + dialog.fields.len() as u16 * FIELD_STEP
        + button_offset
        + BUTTON_HEIGHT
        + text_sections.iter().flatten().count() as u16 * (MIN_TEXT + TEXT_GAP);
    let wanted = text_sections.iter().flatten().map(|section| section.2).sum::<u16>();
    let extra = max_height.saturating_sub(fixed_height).min(wanted);
    let mut used = 0;
    let mut y = INSET;
    for (id, text, additional) in text_sections.into_iter().flatten() {
        let previous = used;
        used += additional;
        // Allocate fractional lines cumulatively so the sections use the full budget.
        let height = MIN_TEXT + used * extra / wanted.max(1) - previous * extra / wanted.max(1);
        place(Item {
            class: 0x81,
            id,
            frame: [INSET, y, inner_width, height],
            style: (ES_READONLY | ES_MULTILINE | ES_AUTOVSCROLL) as u32 | WS_TABSTOP | WS_VSCROLL,
            text,
        });
        y += height + TEXT_GAP;
    }
    for (index, field) in dialog.fields.iter().enumerate() {
        place(Item {
            class: 0x82,
            id: FIRST_LABEL + index as u16,
            frame: [INSET, y, inner_width, 9],
            style: SS_NOPREFIX,
            text: &field.placeholder,
        });
        let password = if field.kind == FieldKind::Text { 0 } else { ES_PASSWORD as u32 };
        place(Item {
            class: 0x81,
            id: FIRST_FIELD + index as u16,
            frame: [INSET, y + 11, inner_width, 14],
            style: WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32 | password,
            text: &field.initial,
        });
        y += FIELD_STEP;
    }
    for (index, x, offset, width) in button_rows.into_iter().rev() {
        let style = if Some(index) == default { BS_DEFPUSHBUTTON } else { BS_PUSHBUTTON };
        place(Item {
            class: 0x80,
            id: FIRST_ACTION + index as u16,
            frame: [x, y + button_offset - offset, width, BUTTON_HEIGHT],
            style: WS_TABSTOP | style as u32,
            text: &dialog.actions[index].title,
        });
    }
    y + button_offset + BUTTON_HEIGHT + INSET
}

struct Layout {
    words: Zeroizing<Vec<u16>>,
    count: u16,
}

impl Layout {
    fn item(&mut self, Item { class, id, frame, style, text }: Item<'_>) {
        if !self.words.len().is_multiple_of(2) {
            self.words.push(0);
        }
        let style = style | WS_VISIBLE | WS_CHILD;
        self.words.extend([style as u16, (style >> 16) as u16, 0, 0]);
        self.words.extend(frame);
        self.words.extend([id, u16::MAX, class]);
        let formatted;
        let text = match id {
            MESSAGE | DETAIL => {
                formatted = text.replace("\r\n", "\n").replace('\n', "\r\n");
                &formatted
            }
            FIRST_ACTION..FIRST_FIELD => {
                formatted = text.replace('&', "&&");
                &formatted
            }
            _ => text,
        };
        self.words.extend(
            text.encode_utf16().map(|unit| if unit == 0 { 0xfffd } else { unit }).chain([0]),
        );
        self.words.push(0);
        self.count += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cordis_desktop_core::dialog::{Action, Field};
    use cordis_desktop_core::keys::KeyBinding;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, FillRect, GetDC,
        GetPixel, GetTextColor, HBRUSH, ReleaseDC, SelectObject,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetFocus, GetKeyboardState, SetKeyboardState, VK_DOWN, VK_F7, VK_F8, VK_F9, VK_Q, VK_W,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateDialogIndirectParamW, DLGC_WANTARROWS, DM_GETDEFID, DestroyWindow, DispatchMessageW,
        GWL_STYLE, GetNextDlgTabItem, GetWindowLongW, IsDialogMessageW, SW_SHOWNOACTIVATE,
        ShowWindow, TranslateMessage,
    };

    #[test]
    fn windows_loads_the_dialog_fields_and_default_button() {
        let dialog = Dialog::new(
            "Sign in",
            Some("Verify the account.".into()),
            vec![Field {
                placeholder: "Password".into(),
                kind: FieldKind::Password,
                initial: "测试".into(),
            }],
            vec![Action::cancel("Cancel"), Action::confirm("Connect")],
        );
        let mut shown = Shown::new(null_mut(), dialog, None);
        let template = template(&shown.dialog).unwrap();
        // SAFETY: the modeless dialog stays hidden and lives only for this
        // test. Its callback state and template both outlive it.
        unsafe {
            let window = CreateDialogIndirectParamW(
                GetModuleHandleW(null()),
                template.as_ptr().cast(),
                shown.owner,
                Some(dialog_proc),
                (&raw mut shown) as LPARAM,
            );
            assert!(!window.is_null(), "{}", std::io::Error::last_os_error());
            let field = GetDlgItem(window, i32::from(FIRST_FIELD));
            let password_style = GetWindowLongW(field, GWL_STYLE) & ES_PASSWORD;
            let value = field_value(window, FIRST_FIELD);
            let entered = SendMessageW(window, DM_GETDEFID, 0, 0) as u16;
            DestroyWindow(window);
            assert_ne!(password_style, 0);
            assert_eq!(value, "测试");
            assert_eq!(entered, FIRST_ACTION + 1);
        }
    }

    #[test]
    fn a_dark_dialog_paints_its_fields_and_preserves_the_native_default_button() {
        let dialog = Dialog::new(
            "Sign in",
            Some("Verify the account.".into()),
            vec![Field::new("Password", FieldKind::Password)],
            vec![Action::cancel("Cancel"), Action::confirm("Connect")],
        );
        let mut shown = Shown::new(null_mut(), dialog, None);
        let template = template(&shown.dialog).unwrap();
        // SAFETY: this test owns a hidden dialog and draws into a private memory DC.
        unsafe {
            let window = CreateDialogIndirectParamW(
                GetModuleHandleW(null()),
                template.as_ptr().cast(),
                shown.owner,
                Some(dialog_proc),
                (&raw mut shown) as LPARAM,
            );
            assert!(!window.is_null());
            apply_theme(window, &shown, true);
            let screen = GetDC(null_mut());
            let context = CreateCompatibleDC(screen);
            let image = CreateCompatibleBitmap(screen, 320, 100);
            ReleaseDC(null_mut(), screen);
            let old = SelectObject(context, image);
            let bounds = RECT { right: 320, bottom: 100, ..Default::default() };
            let foreground_and_background = |message, control| {
                let brush = SendMessageW(window, message, context as WPARAM, control as LPARAM);
                FillRect(context, &bounds, brush as HBRUSH);
                (GetTextColor(context), GetPixel(context, 0, 0))
            };
            let message = GetDlgItem(window, i32::from(MESSAGE));
            let field = GetDlgItem(window, i32::from(FIRST_FIELD));
            let field_colors = foreground_and_background(WM_CTLCOLOREDIT, field);
            let message_colors = foreground_and_background(WM_CTLCOLORSTATIC, message);
            let button = GetDlgItem(window, i32::from(FIRST_ACTION + 1));
            SendMessageW(button, WM_PRINTCLIENT, context as WPARAM, 0);
            let button_face = GetPixel(context, 2, 2);
            SendMessageW(button, BM_SETSTATE, 1, 0);
            SendMessageW(button, WM_PRINTCLIENT, context as WPARAM, 0);
            let pressed_face = GetPixel(context, 2, 2);
            let button_style = GetWindowLongW(button, GWL_STYLE) & BS_TYPEMASK;
            let default = SendMessageW(window, DM_GETDEFID, 0, 0) as u16;

            SelectObject(context, old);
            DeleteObject(image);
            DeleteDC(context);
            apply_theme(window, &shown, false);
            assert!(!shown.dark.get());
            DestroyWindow(window);
            assert_eq!(field_colors, (DARK_TEXT, 0x303030));
            assert_eq!(message_colors, (DARK_TEXT, DARK_SURFACE));
            assert_eq!((button_face, pressed_face), (0x353535, 0x484848));
            assert_eq!(button_style, BS_DEFPUSHBUTTON);
            assert_eq!(default, FIRST_ACTION + 1);
        }
    }

    #[test]
    fn a_small_work_area_keeps_fields_and_wrapped_actions_visible() {
        let dialog = Dialog::new(
            "Sign in",
            Some("Verify the account before connecting.\n".repeat(12)),
            vec![
                Field::new("Login", FieldKind::Text),
                Field { initial: "测试".into(), ..Field::new("Password", FieldKind::Password) },
                Field::new("One-time code", FieldKind::Code),
            ],
            vec![
                Action::cancel("Keep editing"),
                Action {
                    title: "Use current credentials".into(),
                    role: Role::Destructive,
                    shortcuts: Vec::new(),
                },
                Action::confirm("Connect to server"),
            ],
        )
        .with_detail("SSH authentication result\n".repeat(80));
        let mut shown = Shown::new(null_mut(), dialog, None);
        let template = template(&shown.dialog).unwrap();
        // SAFETY: the hidden native test dialog borrows this callback state until destruction.
        unsafe {
            let window = CreateDialogIndirectParamW(
                GetModuleHandleW(null()),
                template.as_ptr().cast(),
                shown.owner,
                Some(dialog_proc),
                (&raw mut shown) as LPARAM,
            );
            assert!(!window.is_null());
            let rect = |handle| {
                let mut bounds = RECT::default();
                GetWindowRect(handle, &mut bounds);
                bounds
            };
            let control = |id| GetDlgItem(window, i32::from(id));
            let before = rect(window);
            let detail_before = rect(control(DETAIL));
            let mut client = RECT::default();
            GetClientRect(window, &mut client);
            let mut small_client = RECT { right: 210, bottom: 207, ..Default::default() };
            MapDialogRect(window, &mut small_client);
            let work = RECT {
                left: before.left + 12,
                top: before.top + 16,
                right: before.right - client.right + small_client.right + 12,
                bottom: before.bottom - client.bottom + small_client.bottom + 16,
            };
            fit_dialog(window, &shown.dialog, work);
            let compact = rect(window);
            let controls = [
                MESSAGE,
                DETAIL,
                FIRST_LABEL,
                FIRST_LABEL + 1,
                FIRST_LABEL + 2,
                FIRST_FIELD,
                FIRST_FIELD + 1,
                FIRST_FIELD + 2,
                FIRST_ACTION,
                FIRST_ACTION + 1,
                FIRST_ACTION + 2,
            ]
            .map(|id| rect(control(id)));
            let value = field_value(window, FIRST_FIELD + 1);
            let default = SendMessageW(window, DM_GETDEFID, 0, 0) as u16;
            fit_dialog(
                window,
                &shown.dialog,
                RECT {
                    left: before.left,
                    top: before.top,
                    right: before.right + 50,
                    bottom: before.bottom + 50,
                },
            );
            let restored = rect(window);
            DestroyWindow(window);

            assert!(compact.left >= work.left && compact.top >= work.top);
            assert!(compact.right <= work.right && compact.bottom <= work.bottom);
            for bounds in controls {
                assert!(bounds.left >= compact.left && bounds.top >= compact.top);
                assert!(bounds.right <= compact.right && bounds.bottom <= compact.bottom);
            }
            assert!(
                controls[1].bottom - controls[1].top < detail_before.bottom - detail_before.top
            );
            assert!(controls[8].bottom <= controls[9].top);
            assert!(controls[9].bottom <= controls[10].top);
            assert_eq!(restored.right - restored.left, before.right - before.left);
            assert_eq!(restored.bottom - restored.top, before.bottom - before.top);
            assert_eq!(value, "测试");
            assert_eq!(default, FIRST_ACTION + 2);
        }
    }

    #[test]
    fn long_dialog_content_can_be_read_with_the_keyboard() {
        let dialog = Dialog::new(
            "Import hosts?",
            Some("Review the changes.".into()),
            vec![Field::new("Label", FieldKind::Text)],
            vec![Action::cancel("Cancel"), Action::confirm("Import")],
        )
        .with_detail("Add a host\n".repeat(80));
        let mut shown = Shown::new(null_mut(), dialog, None);
        let template = template(&shown.dialog).unwrap();
        // SAFETY: the test window uses owned callback data and controls.
        unsafe {
            let window = CreateDialogIndirectParamW(
                GetModuleHandleW(null()),
                template.as_ptr().cast(),
                shown.owner,
                Some(dialog_proc),
                (&raw mut shown) as LPARAM,
            );
            assert!(!window.is_null());
            ShowWindow(window, SW_SHOWNOACTIVATE);
            let message = GetDlgItem(window, i32::from(MESSAGE));
            let detail = GetDlgItem(window, i32::from(DETAIL));
            let field = GetDlgItem(window, i32::from(FIRST_FIELD));
            let next_detail = GetNextDlgTabItem(window, message, 0);
            let next_field = GetNextDlgTabItem(window, detail, 0);
            let key_code = |key| {
                let key = WPARAM::from(key);
                let key_message =
                    MSG { hwnd: detail, message: WM_KEYDOWN, wParam: key, ..Default::default() };
                SendMessageW(detail, WM_GETDLGCODE, key, (&raw const key_message) as LPARAM) as u32
            };
            let nav = [VK_TAB, VK_RETURN, VK_ESCAPE].map(key_code);
            let arrows = key_code(VK_DOWN);
            SendMessageW(window, WM_NEXTDLGCTL, detail as WPARAM, 1);
            let tab = MSG {
                hwnd: detail,
                message: WM_KEYDOWN,
                wParam: WPARAM::from(VK_TAB),
                ..Default::default()
            };
            let handled = IsDialogMessageW(window, &tab);
            let focused = GetFocus();
            DestroyWindow(window);
            assert!(!message.is_null() && !detail.is_null() && !field.is_null());
            assert_eq!(next_detail, detail);
            assert_eq!(next_field, field);
            assert!(
                nav.into_iter()
                    .all(|code| { code & (DLGC_WANTALLKEYS | DLGC_WANTCHARS | DLGC_WANTTAB) == 0 })
            );
            assert_ne!(arrows & DLGC_WANTARROWS, 0);
            assert_ne!(handled, 0);
            assert_eq!(focused, field);
        }
    }

    #[test]
    fn a_native_confirmation_prefers_its_default_button_to_cancel() {
        let dialog = Dialog::confirm(
            "Import hosts?",
            Some("Review the changes.".into()),
            "Import",
            Role::Confirm,
            Vec::new(),
        );
        for dark in [false, true] {
            let mut shown = Shown::new(null_mut(), dialog.clone(), None);
            shown.prefer_dark = Some(dark);
            assert_eq!(send_dialog_key(&mut shown, VK_RETURN, 0, 0), Some(1));
        }
    }

    #[test]
    fn a_close_confirmation_accepts_both_slots_and_ignores_held_keys() {
        use crate::commands::{Bindings, Command};
        let bindings = Bindings::new(
            [("closeTerminal".to_owned(), ["F8", "F9"].map(KeyBinding::parse))].into(),
        );
        let dialog =
            Dialog::confirm("Close Terminal?", None, "Close", Role::Destructive, Vec::new());
        for (key, flags, modifiers, action) in [
            (VK_F7, 0, 0, 0),
            (VK_F8, 1 << 30, 0, 0),
            (VK_F8, 0, MOD_SHIFT, 0),
            (VK_RETURN, 0, 0, 0),
            (VK_F8, 0, 0, 1),
            (VK_F9, 0, 0, 1),
        ] {
            let mut shown = Shown::new(
                null_mut(),
                dialog.clone(),
                Some(Confirmation {
                    action: 1,
                    bindings: bindings.active_slots(Command::CloseTerminal),
                }),
            );
            shown.prefer_dark = Some(true);
            assert_eq!(send_dialog_key(&mut shown, key, flags, modifiers), Some(action));
        }
    }

    #[test]
    fn native_confirmations_use_the_application_close_and_quit_chords() {
        use crate::commands::{Bindings, Command};
        let bindings = Bindings::new(Default::default());
        for (command, key, modifiers) in [
            (Command::CloseTerminal, VK_W, MOD_CONTROL | MOD_SHIFT),
            (Command::CloseTab, VK_W, MOD_CONTROL | MOD_ALT),
            (Command::Quit, VK_Q, MOD_CONTROL | MOD_SHIFT),
        ] {
            let mut shown = Shown::new(
                null_mut(),
                Dialog::confirm("Close?", None, "Close", Role::Destructive, Vec::new()),
                Some(Confirmation { action: 1, bindings: bindings.active_slots(command) }),
            );
            assert_eq!(send_dialog_key(&mut shown, key, 0, modifiers), Some(1), "{command:?}");
        }
    }

    thread_local! {
        static TEST_KEY: Cell<(u16, LPARAM, u32)> = const { Cell::new((0, 0, 0)) };
    }

    fn send_dialog_key(
        shown: &mut Shown,
        key: u16,
        flags: LPARAM,
        modifiers: u32,
    ) -> Option<usize> {
        TEST_KEY.set((key, flags, modifiers));
        let template = template(&shown.dialog).unwrap();
        // SAFETY: the modal window exists only during this call.
        unsafe {
            DialogBoxIndirectParamW(
                GetModuleHandleW(null()),
                template.as_ptr().cast(),
                shown.owner,
                Some(check_dialog_key),
                (&raw mut *shown) as LPARAM,
            );
        }
        shown.reply.as_ref().map(|reply| reply.action)
    }

    unsafe extern "system" fn check_dialog_key(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> isize {
        const PRESS_KEY: u32 = WM_APP + 0x136;
        // SAFETY: this test is running on its native dialog's thread.
        unsafe {
            if message == PRESS_KEY {
                let (_, _, modifiers) = TEST_KEY.get();
                let alt = modifiers & MOD_ALT != 0;
                let key = MSG {
                    hwnd: GetFocus(),
                    message: if alt { WM_SYSKEYDOWN } else { WM_KEYDOWN },
                    wParam: wparam,
                    lParam: lparam | ((alt as LPARAM) << 29),
                    ..Default::default()
                };
                let mut previous = [0; 256];
                if GetKeyboardState(previous.as_mut_ptr()) != 0 {
                    let mut state = previous;
                    for (key, flag) in [
                        (VK_CONTROL, MOD_CONTROL),
                        (VK_MENU, MOD_ALT),
                        (VK_SHIFT, MOD_SHIFT),
                        (VK_LWIN, MOD_WIN),
                        (VK_RWIN, MOD_WIN),
                    ] {
                        state[usize::from(key)] = if modifiers & flag == 0 { 0 } else { 0x80 };
                    }
                    // SetKeyboardState changes only the test thread's message queue.
                    if SetKeyboardState(state.as_ptr()) != 0 {
                        if IsDialogMessageW(window, &key) == 0 {
                            TranslateMessage(&key);
                            DispatchMessageW(&key);
                        }
                        SetKeyboardState(previous.as_ptr());
                    }
                }
                // If the key did not end the dialog, make sure the fixture still exits.
                PostMessageW(window, WM_CLOSE, 0, 0);
                return 1;
            }
            let handled = dialog_proc(window, message, wparam, lparam);
            if message == WM_INITDIALOG {
                let (key, flags, _) = TEST_KEY.get();
                PostMessageW(window, PRESS_KEY, WPARAM::from(key), flags);
            }
            handled
        }
    }

    #[test]
    fn a_destructive_default_requires_explicit_enter() {
        let close = Dialog::confirm("Close?", None, "Close", Role::Destructive, Vec::new());
        assert_eq!(default_button(&close), None);
        assert_eq!(default_button(&Dialog::notice("Done", "")), Some(0));
    }
}
