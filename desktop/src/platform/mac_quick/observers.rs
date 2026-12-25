//! What AppKit reports about the window and the app, and the turns that
//! act on it: notifications, the swizzled panel methods and `later` callbacks.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use cordis_desktop_core::quick::{self, CloseAction};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, class, define_class, msg_send, sel};
use objc2_app_kit::{NSApplication, NSApplicationActivationOptions, NSWindow, NSWindowStyleMask};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};

use super::fill::{self, Fill};
use super::{Follow, Quick, save_frames, try_with_mut, with_mut};
use crate::platform::mac::later;

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this class
    // implements no Drop. The process keeps the one instance alive.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CordisQuickNotes"]
    pub(super) struct Notes;

    unsafe impl NSObjectProtocol for Notes {}

    impl Notes {
        #[unsafe(method(resignedKey:))]
        fn resigned_key(&self, _note: &AnyObject) {
            later(consider_soon);
        }

        #[unsafe(method(becameKey:))]
        fn became_key(&self, _note: &AnyObject) {
            try_with_mut(|quick| quick.fill = quick.fill.returned());
            fill::proceed();
        }

        #[unsafe(method(screenChanged:))]
        fn screen_changed(&self, _note: &AnyObject) {
            on_screen_changed();
            later(|| {
                try_with_mut(|quick| {
                    if let Some(old) = quick.backdrop.take() {
                        old.removeFromSuperview();
                    }
                });
                super::sync_fullscreen_glass();
            });
        }

        #[unsafe(method(resized:))]
        fn resized(&self, _note: &AnyObject) {
            on_resized();
        }

        #[unsafe(method(ordinaryResized:))]
        fn ordinary_resized(&self, _note: &AnyObject) {
            try_with_mut(|quick| {
                if !quick.quick && !quick.placing && quick.after.is_none()
                    && quick.window.isVisible() && !quick.window.inLiveResize()
                {
                    quick.keep_frame();
                }
            });
        }

        #[unsafe(method(enteredFullScreen:))]
        fn entered_full_screen(&self, _note: &AnyObject) {
            later(super::sync_fullscreen_glass);
        }

        #[unsafe(method(exitedFullScreen:))]
        fn exited_full_screen(&self, _note: &AnyObject) {
            super::sync_fullscreen_glass();
            on_exited_full_screen();
        }

        #[unsafe(method(becameActive:))]
        fn became_active(&self, _note: &AnyObject) {
            on_became_active();
        }
    }
);

impl Notes {
    pub(super) fn new(marker: MainThreadMarker) -> Retained<Self> {
        // SAFETY: `init` on a fresh NSObject subclass with no ivars.
        unsafe { msg_send![Self::alloc(marker), init] }
    }
}

/// `canBecomeMainWindow` follows the nonactivating mask. GPUI's panel always
/// answers yes, which would make the summoned window activate the app.
///
/// SAFETY: the method signature is `(NSWindow *) -> BOOL`. The body only
/// reads the style mask of the receiver.
unsafe extern "C-unwind" fn can_become_main(this: &AnyObject, _cmd: Sel) -> Bool {
    let blocked = this
        .downcast_ref::<NSWindow>()
        .is_some_and(|window| window.styleMask().contains(NSWindowStyleMask::NonactivatingPanel));
    Bool::new(!blocked)
}

pub(super) fn swizzle_panel() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    let Some(class) = AnyClass::get(c"GPUIPanel") else {
        DONE.store(false, Ordering::SeqCst);
        return;
    };
    let Some(method) = class.instance_method(sel!(canBecomeMainWindow)) else {
        DONE.store(false, Ordering::SeqCst);
        return;
    };
    // SAFETY: `can_become_main` matches the method being replaced.
    unsafe {
        let imp = std::mem::transmute::<unsafe extern "C-unwind" fn(&AnyObject, Sel) -> Bool, Imp>(
            can_become_main,
        );
        method.set_implementation(imp);
    }
}

type FailedExit = unsafe extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject);

static FAILED_EXIT: OnceLock<FailedExit> = OnceLock::new();

/// GPUI's own handling, then ours on the next turn: AppKit can refuse the
/// exit inside the `toggleFullScreen` that asked for it.
///
/// SAFETY: the method signature is `(NSWindow *) -> void`, the one replaced.
unsafe extern "C-unwind" fn failed_to_exit_full_screen(
    this: &AnyObject,
    cmd: Sel,
    window: *mut AnyObject,
) {
    if let Some(original) = FAILED_EXIT.get() {
        // SAFETY: GPUI's implementation of this selector, called as AppKit would.
        unsafe { original(this, cmd, window) };
    }
    later(on_failed_exit);
}

/// There is no notification for a full-screen exit that failed, only the
/// delegate method, and GPUI's panel is its own delegate.
pub(super) fn swizzle_failed_exit() {
    if FAILED_EXIT.get().is_some() {
        return;
    }
    let Some(method) = AnyClass::get(c"GPUIPanel")
        .and_then(|class| class.instance_method(sel!(windowDidFailToExitFullScreen:)))
    else {
        return;
    };
    // SAFETY: both implementations take the receiver, the selector and the
    // window, and return nothing. Main thread, before the window can fail.
    unsafe {
        let ours = std::mem::transmute::<FailedExit, Imp>(failed_to_exit_full_screen);
        let original = std::mem::transmute::<Imp, FailedExit>(method.implementation());
        if FAILED_EXIT.set(original).is_ok() {
            method.set_implementation(ours);
        }
    }
}

pub(super) fn observe(notes: &Notes, window: &NSWindow) {
    let center: Retained<AnyObject> =
        unsafe { msg_send![class!(NSNotificationCenter), defaultCenter] };
    let notes: &AnyObject = notes;
    let window: &AnyObject = window;
    let notes_of = [
        ("NSWindowDidResignKeyNotification", sel!(resignedKey:), Some(window)),
        ("NSWindowDidBecomeKeyNotification", sel!(becameKey:), Some(window)),
        ("NSWindowDidChangeScreenNotification", sel!(screenChanged:), Some(window)),
        ("NSWindowDidResizeNotification", sel!(ordinaryResized:), Some(window)),
        ("NSWindowDidEndLiveResizeNotification", sel!(resized:), Some(window)),
        ("NSWindowDidEnterFullScreenNotification", sel!(enteredFullScreen:), Some(window)),
        ("NSWindowDidExitFullScreenNotification", sel!(exitedFullScreen:), Some(window)),
        ("NSApplicationDidResignActiveNotification", sel!(resignedKey:), None),
        ("NSApplicationDidBecomeActiveNotification", sel!(becameActive:), None),
    ];
    for (name, selector, object) in notes_of {
        let name = NSString::from_str(name);
        // SAFETY: the selector is declared on `Notes`, which outlives the observation.
        unsafe {
            let _: () = msg_send![
                &*center,
                addObserver: notes,
                selector: selector,
                name: &*name,
                object: object,
            ];
        }
    }
}

fn on_screen_changed() {
    try_with_mut(|quick| {
        if !quick.quick || quick.placing || !quick.window.isVisible() || quick.window.inLiveResize()
        {
            return;
        }
        let Some(screen) = quick.window.screen() else { return };
        quick.place_on(&screen);
        quick.refit();
    });
}

fn on_resized() {
    try_with_mut(|quick| {
        if quick.placing || !quick.window.isVisible() || quick.window.inLiveResize() {
            return;
        }
        if !quick.quick {
            quick.keep_frame();
            return;
        }
        let size = quick.window.frame().size;
        if size.width <= 0.0 || size.height <= 0.0 {
            return;
        }
        quick.prefs.width = Some(size.width);
        quick.prefs.height = Some(size.height);
        save_frames(&quick.prefs);
    });
}

fn on_exited_full_screen() {
    try_with_mut(|quick| {
        quick.asked = None;
        if quick.hide_after_fullscreen {
            quick.hide_after_fullscreen = false;
            quick.after = None;
            quick.put_away();
            return;
        }
        let Some(follow) = quick.after.take() else { return };
        match follow {
            Follow::Present => {
                if let Some(home) = quick.home.as_mut() {
                    home.frame = quick.window.frame();
                }
                quick.present();
            }
            Follow::Restore => {
                let full = quick.home.as_ref().is_some_and(|home| home.full_screen);
                quick.home = None;
                quick.quick = false;
                if full {
                    quick.window.toggleFullScreen(None);
                }
            }
            Follow::ShowMain => {
                let full = quick.home.as_ref().is_some_and(|home| home.full_screen);
                quick.home = None;
                quick.quick = false;
                quick.order_main();
                if full {
                    quick.window.toggleFullScreen(None);
                }
            }
        }
    });
}

fn on_became_active() {
    if fill::proceed() {
        return;
    }
    try_with_mut(|quick| {
        if quick.summoning || quick.revealing {
            return;
        }
        if !quick.quick && quick.after != Some(Follow::Present) {
            return;
        }
        let Some(marker) = MainThreadMarker::new() else { return };
        let app = NSApplication::sharedApplication(marker);
        if quick.window.attachedSheet().is_some() || app.modalWindow().is_some() {
            return;
        }
        if quick.question_open(&app) {
            return;
        }
        quick.show_as_main();
    });
}

fn consider(after_sheet: bool) {
    let Some(marker) = MainThreadMarker::new() else { return };
    let mut defer = false;
    let mut hide = false;
    try_with_mut(|quick| {
        if quick.showing_menu || !quick.window.isVisible() || quick.window.isKeyWindow() {
            return;
        }
        quick.fill = quick.fill.lost_keyboard(fill::elsewhere());
        if quick.fill != Fill::None || quick.window.attachedSheet().is_some() {
            return;
        }
        let app = NSApplication::sharedApplication(marker);
        if app.modalWindow().is_some() || quick.question_open(&app) {
            return;
        }
        if after_sheet {
            defer = true;
            return;
        }
        if app.isActive() || quick.prefs.auto_hide {
            hide = true;
        }
    });
    if defer {
        later(consider_now);
    } else if hide {
        with_mut(Quick::hide);
    }
}

pub(super) fn on_main_toggle() {
    with_mut(Quick::toggle);
}

/// AppKit refused to leave full screen: nothing is waiting on it any more.
fn on_failed_exit() {
    try_with_mut(|quick| {
        // Another panel's failure is not this window's.
        if !quick.fullscreen() {
            return;
        }
        quick.hide_after_fullscreen = false;
        quick.abandon_exit();
    });
}

pub(super) fn on_main_hide_disabled() {
    try_with_mut(|quick| {
        if !quick.prefs.enabled {
            quick.hide();
        }
    });
}

pub(super) fn on_main_replace() {
    on_screen_changed();
}

pub(super) fn on_main_hide_for_close() {
    try_with_mut(|quick| {
        let summoned = quick.quick || quick.after.is_some();
        match quick::close_action(summoned, quick.fullscreen(), quick.prefs.close) {
            CloseAction::Quit => {}
            CloseAction::Dismiss => quick.hide(),
            CloseAction::LeaveFullScreenThenHide => {
                quick.hide_after_fullscreen = true;
                quick.window.toggleFullScreen(None);
            }
            CloseAction::Hide => quick.put_away(),
        }
    });
}

pub(super) fn clear_summoning() {
    try_with_mut(|quick| quick.summoning = false);
}

pub(super) fn clear_revealing() {
    try_with_mut(|quick| quick.revealing = false);
}

fn consider_soon() {
    consider(true);
}

fn consider_now() {
    consider(false);
}

pub(super) fn activate_previous() {
    try_with_mut(|quick| {
        if let Some(app) = quick.previous.take() {
            let _ = app.activateWithOptions(NSApplicationActivationOptions::empty());
        }
    });
}
