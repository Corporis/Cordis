//! A `Dialog` as the Mac app shows one (`DialogSurfaceMac`): an alert sheet
//! on the window. The primary action first, then Cancel. A destructive
//! verb is marked and has no Return; Cancel has Escape (Return too when it
//! is the only button); a confirmation that is the default has Return. A
//! chord the dialog names — ⌘W again for Close — presses its button while
//! the sheet is the key window.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSButton, NSColor, NSEvent, NSEventMask,
    NSEventModifierFlags, NSFont, NSFontAttributeName, NSForegroundColorAttributeName,
    NSModalResponse, NSScrollView, NSSecureTextField, NSTextContent, NSTextContentTypeOneTimeCode,
    NSTextContentTypePassword, NSTextField, NSTextView, NSView,
};
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSMutableAttributedString, NSPoint, NSRect, NSSize, NSString,
};
use tether_desktop_core::dialog::{Dialog, FieldKind, Reply, Role, Shortcut};
use tokio::sync::oneshot;

use super::mac::content_view;

/// `UIStyle.panelWidth` and `controlHeight`; fields stack `Space.inline` apart.
const FIELD_WIDTH: f64 = 420.0;
const FIELD_HEIGHT: f64 = 22.0;
const FIELD_GAP: f64 = 6.0;
/// A diff is at most this tall, and scrolls past it.
const DETAIL_MAX: f64 = 220.0;
const DETAIL_LINE: f64 = 14.0;
const DETAIL_INSET: f64 = 4.0;

/// Shows `dialog` as a sheet. The answer is the action and the fields'
/// values; `None` when it could not be shown.
pub fn ask(window: &gpui::Window, dialog: &Dialog) -> oneshot::Receiver<Option<Reply>> {
    let (sender, receiver) = oneshot::channel();
    let Some(marker) = MainThreadMarker::new() else {
        let _ = sender.send(None);
        return receiver;
    };
    let Some(sheet_parent) = content_view(window).ok().and_then(|view| view.window()) else {
        let _ = sender.send(None);
        return receiver;
    };
    let alert = NSAlert::new(marker);
    alert.setMessageText(&NSString::from_str(&dialog.title));
    alert.setInformativeText(&NSString::from_str(dialog.message.as_deref().unwrap_or("")));
    let order = dialog.button_order();
    let mut chords: Vec<(Shortcut, Retained<NSButton>)> = Vec::new();
    for &index in &order {
        let action = &dialog.actions[index];
        let button = alert.addButtonWithTitle(&NSString::from_str(&action.title));
        let key = match action.role {
            Role::Destructive => {
                button.setHasDestructiveAction(true);
                ""
            }
            Role::Cancel if dialog.actions.len() == 1 => "\r",
            Role::Cancel => "\u{1b}",
            Role::Confirm if dialog.default_action() == Some(index) => "\r",
            Role::Confirm => "",
        };
        button.setKeyEquivalent(&NSString::from_str(key));
        button.setKeyEquivalentModifierMask(NSEventModifierFlags::empty());
        chords.extend(action.shortcuts.iter().map(|shortcut| (*shortcut, button.clone())));
    }
    let boxes = fields(&alert, dialog, marker);
    let monitor = watch(alert.window(), chords);
    let sender = RefCell::new(Some(sender));
    let handler = RcBlock::new(move |response: NSModalResponse| {
        if let Some(monitor) = monitor.borrow_mut().take() {
            // SAFETY: the monitor came from `addLocalMonitorForEventsMatchingMask`.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
        let chosen = usize::try_from(response - NSAlertFirstButtonReturn)
            .ok()
            .and_then(|button| order.get(button).copied())
            .map(|action| Reply {
                action,
                values: boxes.iter().map(|field| field.stringValue().to_string()).collect(),
            });
        if let Some(sender) = sender.borrow_mut().take() {
            let _ = sender.send(chosen);
        }
    });
    alert.beginSheetModalForWindow_completionHandler(&sheet_parent, Some(&handler));
    receiver
}

/// Takes down the sheet on `window`, if one is up: a question nobody is
/// waiting on any more. Its `ask` answers `None`.
pub fn dismiss(window: &gpui::Window) {
    let Some(parent) = content_view(window).ok().and_then(|view| view.window()) else { return };
    if let Some(sheet) = parent.attachedSheet() {
        parent.endSheet(&sheet);
    }
}

/// One box per field, stacked in the alert's accessory view; the first has
/// the keyboard (`DialogSurfaceMac.box`).
fn fields(
    alert: &NSAlert,
    dialog: &Dialog,
    marker: MainThreadMarker,
) -> Vec<Retained<NSTextField>> {
    if dialog.fields.is_empty() && dialog.detail.is_none() {
        return Vec::new();
    }
    let count = dialog.fields.len() as f64;
    let boxes_height =
        if count > 0.0 { count * FIELD_HEIGHT + (count - 1.0) * FIELD_GAP } else { 0.0 };
    let detail_height = dialog.detail.as_deref().map(detail_height).unwrap_or(0.0);
    let gap = if count > 0.0 && detail_height > 0.0 { FIELD_GAP } else { 0.0 };
    let height = detail_height + gap + boxes_height;
    // The diff on top, the fields under it.
    let frame = |index: usize| {
        let top = detail_height + gap + index as f64 * (FIELD_HEIGHT + FIELD_GAP);
        NSRect::new(
            NSPoint::new(0.0, height - top - FIELD_HEIGHT),
            NSSize::new(FIELD_WIDTH, FIELD_HEIGHT),
        )
    };
    let stack = NSView::initWithFrame(
        NSView::alloc(marker),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(FIELD_WIDTH, height)),
    );
    let boxes: Vec<Retained<NSTextField>> = dialog
        .fields
        .iter()
        .enumerate()
        .map(|(index, field)| {
            let text: Retained<NSTextField> = match field.kind {
                FieldKind::Text => {
                    NSTextField::initWithFrame(NSTextField::alloc(marker), frame(index))
                }
                FieldKind::Password | FieldKind::Code => {
                    Retained::into_super(NSSecureTextField::initWithFrame(
                        NSSecureTextField::alloc(marker),
                        frame(index),
                    ))
                }
            };
            text.setPlaceholderString(Some(&NSString::from_str(&field.placeholder)));
            text.setStringValue(&NSString::from_str(&field.initial));
            style(&text, field.kind);
            stack.addSubview(&text);
            text
        })
        .collect();
    if let Some(detail) = &dialog.detail {
        let origin = NSPoint::new(0.0, height - detail_height);
        stack.addSubview(&diff(detail, origin, detail_height, marker));
    }
    alert.setAccessoryView(Some(&stack));
    alert.layout();
    if let Some(first) = boxes.first() {
        alert.window().setInitialFirstResponder(Some(first));
    }
    boxes
}

/// A field as `DialogSurfaceMac.box` makes one: the system's size, one
/// line that scrolls, and its content named. A code is a one-time code, so
/// AutoFill offers the code a message brought rather than every saved login.
fn style(text: &NSTextField, kind: FieldKind) {
    text.setFont(Some(&NSFont::systemFontOfSize(NSFont::systemFontSize())));
    if let Some(cell) = text.cell() {
        cell.setUsesSingleLineMode(true);
        cell.setScrollable(true);
    }
    // SAFETY: AppKit's constant strings, alive for the process.
    let content = match kind {
        FieldKind::Text => None,
        FieldKind::Password => Some(unsafe { NSTextContentTypePassword }),
        FieldKind::Code => Some(unsafe { NSTextContentTypeOneTimeCode }),
    };
    if let Some(content) = content {
        text.setContentType(Some(content));
    }
}

fn detail_height(text: &str) -> f64 {
    let lines = text.split('\n').count() as f64;
    (lines * DETAIL_LINE + DETAIL_INSET * 2.0).clamp(FIELD_HEIGHT * 2.0, DETAIL_MAX)
}

/// `DialogSurfaceMac.diffScroll`: the diff, selectable, in small monospaced
/// type, added lines green and removed ones red.
fn diff(
    text: &str,
    origin: NSPoint,
    height: f64,
    marker: MainThreadMarker,
) -> Retained<NSScrollView> {
    let frame = NSRect::new(origin, NSSize::new(FIELD_WIDTH, height));
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(marker), frame);
    scroll.setDrawsBackground(false);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    // Overlay scrollers take no room: the text is as wide as the frame.
    let size = frame.size;
    let view = NSTextView::initWithFrame(
        NSTextView::alloc(marker),
        NSRect::new(NSPoint::new(0.0, 0.0), size),
    );
    view.setEditable(false);
    view.setSelectable(true);
    view.setDrawsBackground(false);
    view.setRichText(true);
    view.setTextContainerInset(NSSize::new(DETAIL_INSET, DETAIL_INSET));
    view.setVerticallyResizable(true);
    view.setHorizontallyResizable(false);
    if let Some(storage) = unsafe { view.textStorage() } {
        storage.setAttributedString(&colored(text));
    }
    scroll.setDocumentView(Some(&view));
    scroll
}

fn colored(text: &str) -> Retained<NSMutableAttributedString> {
    let font = NSFont::monospacedSystemFontOfSize_weight(NSFont::smallSystemFontSize(), 0.0);
    let result = NSMutableAttributedString::new();
    let lines: Vec<&str> = text.split('\n').collect();
    for (index, line) in lines.iter().enumerate() {
        let color = if line.starts_with('+') {
            NSColor::systemGreenColor()
        } else if line.starts_with('-') {
            NSColor::systemRedColor()
        } else {
            NSColor::labelColor()
        };
        let end = if index + 1 < lines.len() { "\n" } else { "" };
        // SAFETY: AppKit's attribute names, with values of the types they take.
        let attributes = unsafe {
            NSDictionary::<NSString, AnyObject>::from_slices(
                &[NSFontAttributeName, NSForegroundColorAttributeName],
                &[
                    &*Retained::into_super(Retained::into_super(font.clone())),
                    &*Retained::into_super(color),
                ],
            )
        };
        let piece = unsafe {
            NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &NSString::from_str(&format!("{line}{end}")),
                Some(&attributes),
            )
        };
        result.appendAttributedString(&piece);
    }
    result
}

type Monitor = Rc<RefCell<Option<Retained<AnyObject>>>>;

/// The dialog's chords, heard only while its sheet is the key window.
fn watch(
    sheet: Retained<objc2_app_kit::NSWindow>,
    chords: Vec<(Shortcut, Retained<NSButton>)>,
) -> Monitor {
    if chords.is_empty() {
        return Rc::new(RefCell::new(None));
    }
    let block = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: AppKit hands the monitor a live event.
        let event = unsafe { event.as_ref() };
        // Monitors run on the main thread, where AppKit delivers events.
        let Some(marker) = MainThreadMarker::new() else {
            return event as *const NSEvent as *mut NSEvent;
        };
        let ours = event
            .window(marker)
            .is_some_and(|window| Retained::as_ptr(&window) == Retained::as_ptr(&sheet));
        let pressed =
            ours.then(|| chords.iter().find(|(chord, _)| matches(*chord, event))).flatten();
        match pressed {
            Some((_, button)) => {
                // SAFETY: a button of this alert, pressed on the main thread.
                unsafe { button.performClick(None) };
                std::ptr::null_mut()
            }
            None => event as *const NSEvent as *mut NSEvent,
        }
    });
    // SAFETY: the handler returns the event or null, as the monitor expects.
    let monitor = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &block)
    };
    Rc::new(RefCell::new(monitor))
}

fn matches(chord: Shortcut, event: &NSEvent) -> bool {
    let flags = event.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
    let key = event
        .charactersIgnoringModifiers()
        .map(|text| text.to_string().to_lowercase())
        .unwrap_or_default();
    match chord {
        // Return and keypad Enter.
        Shortcut::Enter => flags.is_empty() && matches!(event.keyCode(), 36 | 76),
        Shortcut::Command(c) => flags == NSEventModifierFlags::Command && key == c.to_string(),
        Shortcut::CommandOption(c) => {
            flags == NSEventModifierFlags::Command | NSEventModifierFlags::Option
                && key == c.to_string()
        }
    }
}
