//! The workspace window as the quick terminal.
//!
//! GPUI opens it as a panel. The shortcut shows that same window on the
//! display under the pointer, key without activating the app, so it can join
//! any Space. Closing the summon puts the window back. The Dock and the
//! menu bar open the main window. Hide, from When the Window Closes, orders
//! it out and leaves the sessions running.
//!
//! The Carbon hotkey runs inside the window server's event. Show and hide
//! on the next turn, after that event has returned, or the server waits on
//! the handler and the window never comes back.

mod backdrop;
mod fill;
mod geometry;
mod hotkey;
mod observers;
mod panel;
mod status_item;

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::time::Instant;

use cordis_desktop_core::quick::{self, Preferences};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::{
    NSApplication, NSMenu, NSPanel, NSRunningApplication, NSStatusBarButton, NSStatusItem,
    NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowLevel,
    NSWindowTabbingMode,
};
use objc2_foundation::{NSRect, NSSize};

use super::CloseDecision;
use super::mac::later;
pub(super) use fill::fill;
use geometry::{level_of, ns_rect, screens};
pub(super) use hotkey::key_code;
use observers::{
    Notes, observe, on_main_hide_disabled, on_main_hide_for_close, on_main_replace, on_main_toggle,
    swizzle_failed_exit, swizzle_panel,
};
use status_item::StatusTarget;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Follow {
    Present,
    Restore,
    ShowMain,
}

struct Home {
    frame: NSRect,
    visible: bool,
    miniaturized: bool,
    full_screen: bool,
    collection: NSWindowCollectionBehavior,
    min_size: NSSize,
    content_min: NSSize,
    animation: NSWindowAnimationBehavior,
    autosave: String,
    /// Window numbers of every app's windows in front of it on this Space,
    /// nearest first. Closing the summon puts it back under them.
    in_front: Vec<isize>,
}

struct Quick {
    window: Retained<NSWindow>,
    backdrop: Option<Retained<objc2_app_kit::NSImageView>>,
    notes: Retained<Notes>,
    status_target: Retained<StatusTarget>,
    prefs: Preferences,
    home: Option<Home>,
    quick: bool,
    placing: bool,
    after: Option<Follow>,
    /// When the full-screen exit `after` waits on was asked for.
    asked: Option<Instant>,
    previous: Option<Retained<NSRunningApplication>>,
    status: Option<Retained<NSStatusItem>>,
    hotkeys: Vec<NonNull<c_void>>,
    /// The shortcut slots Carbon would not register.
    refused: [bool; 2],
    bindings: [Option<cordis_desktop_core::keys::KeyBinding>; 2],
    handler: Option<NonNull<c_void>>,
    holds_menu_bar: bool,
    summoning: bool,
    revealing: bool,
    showing_menu: bool,
    fill: fill::Fill,
    hide_after_fullscreen: bool,
    warned: bool,
}

struct ArmedMenu {
    button: Retained<NSStatusBarButton>,
    _menu: Retained<NSMenu>,
}

thread_local! {
    static QUICK: RefCell<Option<Quick>> = const { RefCell::new(None) };
}

fn with_mut(body: impl FnOnce(&mut Quick)) {
    QUICK.with(|slot| {
        if let Some(quick) = slot.borrow_mut().as_mut() {
            body(quick);
        }
    });
}

fn try_with_mut(body: impl FnOnce(&mut Quick)) {
    let _ = QUICK.try_with(|slot| {
        let Ok(mut quick) = slot.try_borrow_mut() else { return };
        if let Some(quick) = quick.as_mut() {
            body(quick);
        }
    });
}

/// Summoned, or about to be once full screen has finished leaving.
/// A borrow already held is treated as summoned, so a nested placement
/// cannot move the window out from under the summon that holds it.
pub(super) fn is_summoned() -> bool {
    QUICK
        .try_with(|slot| match slot.try_borrow() {
            Err(_) => true,
            Ok(quick) => quick
                .as_ref()
                .is_some_and(|quick| quick.quick || quick.after == Some(Follow::Present)),
        })
        .unwrap_or(true)
}

pub(super) fn resting_level() -> NSWindowLevel {
    let on_top = QUICK
        .try_with(|slot| {
            slot.try_borrow()
                .ok()
                .is_some_and(|quick| quick.as_ref().is_some_and(|quick| quick.prefs.always_on_top))
        })
        .unwrap_or(false);
    level_of(on_top)
}

/// A panel does not hide when another app is front, and it is not a floating
/// panel except while summoned or when asked to stay on top.
pub(super) fn prepare(window: &NSWindow) {
    window.setHidesOnDeactivate(false);
    if let Some(panel) = window.downcast_ref::<NSPanel>() {
        panel.setFloatingPanel(false);
        panel.setBecomesKeyOnlyIfNeeded(false);
    }
    window.setExcludedFromWindowsMenu(false);
    window.setAnimationBehavior(NSWindowAnimationBehavior::DocumentWindow);
    window.setTabbingMode(NSWindowTabbingMode::Disallowed);
}

pub fn attach(title: &str) {
    let Some(marker) = MainThreadMarker::new() else { return };
    if QUICK.with(|slot| slot.borrow().is_some()) {
        return;
    }
    swizzle_panel();
    swizzle_failed_exit();
    let Some(window) = find_window(title, marker) else {
        eprintln!("cordis-desktop: quick terminal: window missing");
        return;
    };
    prepare(&window);
    let notes = Notes::new(marker);
    let status_target = StatusTarget::new(marker);
    let prefs = Preferences::load();
    window.setLevel(level_of(prefs.always_on_top));
    QUICK.with(|slot| {
        *slot.borrow_mut() = Some(Quick {
            window,
            backdrop: None,
            notes,
            status_target,
            prefs,
            home: None,
            quick: false,
            placing: false,
            after: None,
            asked: None,
            previous: None,
            status: None,
            hotkeys: Vec::new(),
            refused: [false, false],
            bindings: [None, None],
            handler: None,
            holds_menu_bar: false,
            summoning: false,
            revealing: false,
            showing_menu: false,
            fill: fill::Fill::None,
            hide_after_fullscreen: false,
            warned: false,
        });
    });
    QUICK.with(|slot| {
        let quick = slot.borrow();
        let Some(quick) = quick.as_ref() else { return };
        observe(&quick.notes, &quick.window);
    });
    sync_fullscreen_glass();
    with_mut(|quick| {
        quick.refresh_hotkey();
        quick.refresh_status();
    });
}

pub(crate) fn sync_fullscreen_glass() {
    try_with_mut(|quick| backdrop::sync(&quick.window, quick.fullscreen(), &mut quick.backdrop));
}

pub fn reveal() {
    with_mut(Quick::show_as_main);
}

/// Cordis in front of whatever app is. The cooperative `activate` is the
/// front app's to refuse, and it refuses one that follows a click on the
/// menu-bar icon: the window was shown and stayed behind it.
fn activate_app() {
    let Some(marker) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(marker);
    // SAFETY: `activateIgnoringOtherApps:` takes a BOOL and returns nothing.
    let _: () = unsafe { msg_send![&app, activateIgnoringOtherApps: true] };
}

/// The Dock was clicked while another window of ours was up, which GPUI
/// does not report. A window that was hidden comes back; one in the Dock
/// is left to its miniature.
pub(super) fn reveal_hidden() {
    try_with_mut(|quick| {
        if !quick.window.isVisible() && !quick.window.isMiniaturized() {
            quick.show_as_main();
        }
    });
}

/// The ordinary frame from the last launch, when a display still shows it.
pub(super) fn remembered_frame(marker: MainThreadMarker) -> Option<NSRect> {
    let frame =
        QUICK.try_with(|slot| slot.try_borrow().ok()?.as_ref()?.prefs.frame).ok().flatten()?;
    if quick::on_screen(frame, &screens(marker)) {
        Some(ns_rect(frame))
    } else {
        super::mac::workspace_frame(marker, ns_rect(frame).size)
    }
}

/// Before the process goes: where the ordinary window was left.
pub(crate) fn keep_frame() {
    try_with_mut(Quick::keep_frame);
}

/// The menu command runs inside a GPUI update, where GPUI cannot take the
/// resize a frame change reports. Next turn, as the shortcut does.
pub fn toggle() {
    later(on_main_toggle);
}

/// Registers the shortcut's chords. `true` for a slot that is set and could
/// not be registered: another app owns it, or the key has no code here.
pub fn shortcuts(bindings: [Option<cordis_desktop_core::keys::KeyBinding>; 2]) -> [bool; 2] {
    let mut refused = [false, false];
    with_mut(|quick| {
        if quick.bindings != bindings {
            quick.bindings = bindings;
            quick.warned = false;
            quick.refresh_hotkey();
            quick.refresh_status();
        }
        refused = quick.refused;
    });
    refused
}

pub fn apply() {
    with_mut(|quick| {
        let was = quick.prefs.enabled;
        quick.prefs = Preferences::load();
        if was && !quick.prefs.enabled {
            // Settings calls this inside a GPUI update. The frame goes back next turn.
            later(on_main_hide_disabled);
        }
        if !quick.quick {
            quick.window.setLevel(level_of(quick.prefs.always_on_top));
        }
        quick.refresh_hotkey();
        quick.refresh_status();
    });
}

pub fn reset_size() {
    with_mut(|quick| {
        quick.prefs.width = None;
        quick.prefs.height = None;
        save_frames(&quick.prefs);
    });
    // Settings calls this inside a GPUI update. The frame changes next turn.
    later(on_main_replace);
}

pub fn present_for_question() {
    with_mut(|quick| {
        let needs = quick.quick
            || quick.after.is_some()
            || !quick.window.isVisible()
            || quick.window.isMiniaturized();
        if needs {
            quick.show_as_main();
        }
    });
}

/// Summoned, the close button only dismisses the overlay (`hide_for_close`).
pub fn close_decision() -> CloseDecision {
    QUICK
        .try_with(|slot| match slot.try_borrow() {
            Err(_) => CloseDecision::Hide,
            Ok(quick) => match quick.as_ref() {
                None => CloseDecision::Allow,
                Some(quick) if quick.quick || quick.after.is_some() => CloseDecision::Hide,
                Some(quick) => match quick.prefs.close {
                    quick::CloseWindow::Quit => CloseDecision::Quit,
                    quick::CloseWindow::Hide => CloseDecision::Hide,
                },
            },
        })
        .unwrap_or(CloseDecision::Hide)
}

/// GPUI asks whether to close inside an update. The window goes next turn.
pub fn hide_for_close() {
    later(on_main_hide_for_close);
}

fn find_window(title: &str, marker: MainThreadMarker) -> Option<Retained<NSWindow>> {
    let windows = NSApplication::sharedApplication(marker).windows();
    let mut index = 0;
    while index < windows.count() {
        let window = windows.objectAtIndex(index);
        index += 1;
        if window.title().to_string() == title {
            return Some(window);
        }
    }
    None
}

/// The summoned size and the ordinary frame, over whatever Settings saved.
fn save_frames(quick: &Preferences) {
    let prefs = Preferences {
        width: quick.width,
        height: quick.height,
        frame: quick.frame,
        ..Preferences::load()
    };
    // Best effort: a frame not remembered only means the window comes back
    // at its last saved place. Nothing a person could do about it is lost.
    if let Err(error) = prefs.try_save() {
        eprintln!("cordis-desktop: the window frame was not remembered: {error}");
    }
}
