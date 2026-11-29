//! The window itself: summoning it, putting it back, its style, its screen
//! and the Dock.

use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSFloatingWindowLevel, NSNormalWindowLevel,
    NSRunningApplication, NSScreen, NSWindow, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior, NSWindowNumberListOptions, NSWindowOrderingMode, NSWindowStyleMask,
    NSWorkspace,
};
use objc2_foundation::{NSObjectProtocol, NSRect, NSString};
use tether_desktop_core::quick;
use tether_ui::Chrome;

use super::geometry::{frame_of, level_of, minimum_size, mouse_screen, ns_rect, screens};
use super::observers::{activate_previous, clear_revealing, clear_summoning};
use super::{Follow, Home, Quick, save_frames};
use crate::platform::mac::{later, restyle};

impl Quick {
    pub(super) fn fullscreen(&self) -> bool {
        self.window.styleMask().contains(NSWindowStyleMask::FullScreen)
    }

    pub(super) fn shown(&self) -> bool {
        self.quick && self.window.isVisible()
    }

    pub(super) fn toggle(&mut self) {
        if !self.prefs.enabled {
            return;
        }
        self.forget_stalled_exit();
        if self.after.is_some() {
            self.leave(false);
            return;
        }
        if self.shown() && self.window.isKeyWindow() && self.window.isOnActiveSpace() {
            self.leave(false);
        } else {
            self.show();
        }
    }

    fn show(&mut self) {
        if !self.prefs.enabled {
            return;
        }
        if self.fullscreen() && !self.quick {
            self.begin_fullscreen(Follow::Present);
            return;
        }
        if !self.quick {
            self.remember_home();
        }
        self.present();
    }

    fn begin_fullscreen(&mut self, follow: Follow) {
        if self.home.is_none() {
            self.remember_home();
        }
        self.after = Some(follow);
        self.asked = Some(Instant::now());
        self.window.toggleFullScreen(None);
    }

    /// Only the exit notification clears `after`. One that never comes would
    /// leave the shortcut and the Dock waiting on it for good.
    fn forget_stalled_exit(&mut self) {
        if self.after.is_none() {
            return;
        }
        let waited = self.asked.map_or(Duration::MAX, |asked| asked.elapsed());
        if quick::exit_stalled(self.fullscreen(), waited) {
            self.abandon_exit();
        }
    }

    /// The window is wherever AppKit left it. A home remembered for the
    /// summon that did not happen is not where it is now.
    pub(super) fn abandon_exit(&mut self) {
        self.after = None;
        self.asked = None;
        if !self.quick {
            self.home = None;
        }
    }

    /// The saved frame, or the workspace frame when the display it was on
    /// is gone.
    fn home_frame(&self, saved: NSRect) -> NSRect {
        let Some(marker) = MainThreadMarker::new() else { return saved };
        if quick::on_screen(frame_of(saved), &screens(marker)) {
            return saved;
        }
        crate::platform::mac::workspace_frame(marker, saved.size).unwrap_or(saved)
    }

    /// The ordinary frame, kept apart from the summoned size. Not a full
    /// screen's, and not the sliver AppKit can leave a window at.
    pub(super) fn keep_frame(&mut self) {
        let frame = match &self.home {
            Some(home) if self.quick || self.after.is_some() => {
                (!home.full_screen).then_some(home.frame)
            }
            _ => (!self.fullscreen()).then(|| self.window.frame()),
        };
        let Some(frame) = frame.map(frame_of) else { return };
        let minimum = minimum_size();
        if frame.width < minimum.width
            || frame.height < minimum.height
            || self.prefs.frame == Some(frame)
        {
            return;
        }
        self.prefs.frame = Some(frame);
        save_frames(&self.prefs);
    }

    pub(super) fn present(&mut self) {
        if !self.prefs.enabled {
            return;
        }
        self.quick = true;
        // Cleared next turn, so the activation this ordering can post does
        // not immediately put the window back.
        self.summoning = true;
        later(clear_summoning);
        self.note_front();
        unhide_quietly();
        self.apply_style();
        if self.window.isMiniaturized() {
            self.window.deminiaturize(None);
        }
        if self.window.isVisible() && !self.window.isOnActiveSpace() {
            self.window.orderOut(None);
        }
        self.placing = true;
        if let Some(screen) = self.screen_of() {
            self.place_on(&screen);
        }
        self.window.orderFrontRegardless();
        if let Some(screen) = self.screen_of() {
            self.place_on(&screen);
        }
        self.placing = false;
        // Key, without `makeKeyAndOrderFront` and without activating the app.
        self.window.makeKeyWindow();
        self.refit();
    }

    pub(super) fn show_as_main(&mut self) {
        if self.quick || self.after.is_some() {
            self.leave(true);
            return;
        }
        self.order_main();
    }

    pub(super) fn hide(&mut self) {
        if self.quick || self.after.is_some() {
            self.leave(false);
        }
    }

    fn leave(&mut self, show_main: bool) {
        self.forget_stalled_exit();
        if self.after.is_some() {
            self.after = Some(if show_main { Follow::ShowMain } else { Follow::Restore });
            return;
        }
        if !self.quick {
            if show_main {
                self.order_main();
            }
            return;
        }
        let Some(saved) = self.home.take() else {
            self.quick = false;
            if show_main {
                self.order_main();
            }
            return;
        };
        self.quick = false;
        self.placing = true;
        self.restore_style(&saved);
        let keep = show_main || (saved.visible && !saved.miniaturized);
        let display = keep && self.window.isVisible();
        let frame = self.home_frame(saved.frame);
        self.window.setFrame_display(frame, display);
        let _ = self.window.setFrameAutosaveName(&NSString::from_str(&saved.autosave));
        self.window.setFrame_display(frame, display);
        self.placing = false;
        self.refit();
        if show_main {
            self.order_main();
            if saved.full_screen {
                self.window.toggleFullScreen(None);
            }
            self.previous = None;
            return;
        }
        if saved.miniaturized {
            self.window.miniaturize(None);
            return;
        }
        if !saved.visible {
            let marker = MainThreadMarker::new();
            let active = marker.is_some_and(|marker| {
                NSApplication::sharedApplication(marker).isActive() && self.window.isKeyWindow()
            });
            self.window.orderOut(None);
            self.return_focus(active);
            return;
        }
        if saved.full_screen {
            self.window.toggleFullScreen(None);
        } else {
            self.restack(&saved.in_front);
        }
        self.return_focus(true);
    }

    /// Back under the windows that were in front of it before the shortcut,
    /// rather than left on top of them: the summon raised it.
    fn restack(&self, in_front: &[isize]) {
        let Some(marker) = MainThreadMarker::new() else { return };
        if let Some(number) = quick::restack_below(in_front, &on_screen(marker)) {
            self.window.orderWindow_relativeTo(NSWindowOrderingMode::Below, number);
        }
    }

    /// The close button put a summoned window away. Back at its own frame,
    /// still windowed: the shortcut is what re-enters full screen.
    fn restore_for_hide(&mut self) {
        let Some(saved) = self.home.take() else {
            self.quick = false;
            return;
        };
        self.quick = false;
        self.placing = true;
        self.restore_style(&saved);
        let frame = self.home_frame(saved.frame);
        self.window.setFrame_display(frame, false);
        let _ = self.window.setFrameAutosaveName(&NSString::from_str(&saved.autosave));
        self.window.setFrame_display(frame, false);
        self.placing = false;
        self.refit();
    }

    pub(super) fn put_away(&mut self) {
        if self.quick {
            self.restore_for_hide();
        }
        self.keep_frame();
        self.window.orderOut(None);
        if quick::hides_dock(self.prefs.close, false, self.another_open()) {
            self.leave_dock();
        }
    }

    pub(super) fn order_main(&mut self) {
        self.return_to_dock();
        self.revealing = true;
        later(clear_revealing);
        self.previous = None;
        if self.window.isMiniaturized() {
            self.window.deminiaturize(None);
        }
        self.window.makeKeyAndOrderFront(None);
        if let Some(marker) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(marker);
            // SAFETY: `activate` is NSApplication's parameterless activation.
            let _: () = unsafe { msg_send![&app, activate] };
        }
    }

    fn return_focus(&mut self, returns: bool) {
        if !returns {
            self.previous = None;
            return;
        }
        if self.previous.is_some() {
            later(activate_previous);
        }
    }

    fn remember_home(&mut self) {
        let window = &self.window;
        self.home = Some(Home {
            frame: window.frame(),
            visible: window.isVisible() && !window.isMiniaturized(),
            miniaturized: window.isMiniaturized(),
            full_screen: window.styleMask().contains(NSWindowStyleMask::FullScreen),
            collection: window.collectionBehavior(),
            min_size: window.minSize(),
            content_min: window.contentMinSize(),
            animation: window.animationBehavior(),
            autosave: window.frameAutosaveName().to_string(),
            in_front: self.in_front(),
        });
    }

    /// Every app's windows in front of this one, nearest first. None when it
    /// is not up on this Space: there is no place among them to go back to.
    fn in_front(&self) -> Vec<isize> {
        let window = &self.window;
        let Some(marker) = MainThreadMarker::new() else { return Vec::new() };
        if !window.isVisible() || !window.isOnActiveSpace() || self.fullscreen() {
            return Vec::new();
        }
        quick::in_front_of(&on_screen(marker), window.windowNumber())
    }

    fn apply_style(&self) {
        let mut mask = self.window.styleMask();
        mask.insert(NSWindowStyleMask::NonactivatingPanel);
        restyle(&self.window, mask);
        self.window.setLevel(NSFloatingWindowLevel);
        let mut behavior = self.window.collectionBehavior();
        behavior.remove(
            NSWindowCollectionBehavior::MoveToActiveSpace
                | NSWindowCollectionBehavior::FullScreenPrimary
                | NSWindowCollectionBehavior::FullScreenNone
                | NSWindowCollectionBehavior::Primary
                | NSWindowCollectionBehavior::Auxiliary,
        );
        behavior.insert(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        self.window.setCollectionBehavior(behavior);
        self.window.setAnimationBehavior(NSWindowAnimationBehavior::None);
        let _ = self.window.setFrameAutosaveName(&NSString::from_str(""));
        let minimum = minimum_size();
        self.window.setContentMinSize(minimum);
        self.window.setMinSize(minimum);
    }

    fn restore_style(&self, saved: &Home) {
        let mut mask = self.window.styleMask();
        mask.remove(NSWindowStyleMask::NonactivatingPanel);
        restyle(&self.window, mask);
        self.window.setLevel(level_of(self.prefs.always_on_top));
        self.window.setCollectionBehavior(saved.collection);
        self.window.setAnimationBehavior(saved.animation);
        self.window.setContentMinSize(saved.content_min);
        self.window.setMinSize(saved.min_size);
    }

    pub(super) fn place_on(&mut self, screen: &NSScreen) {
        let frame = quick::overlay_frame(
            frame_of(screen.visibleFrame()),
            self.prefs.summoned_size(),
            (f64::from(Chrome::WINDOW_MIN_WIDTH), quick::MIN_HEIGHT),
        );
        let was = self.placing;
        self.placing = true;
        self.window.setFrame_display(ns_rect(frame), self.window.isVisible());
        self.placing = was;
    }

    fn screen_of(&self) -> Option<Retained<NSScreen>> {
        let marker = MainThreadMarker::new()?;
        mouse_screen(marker)
            .or_else(|| self.window.screen())
            .or_else(|| NSScreen::mainScreen(marker))
    }

    pub(super) fn refit(&self) {
        if let Some(view) = self.window.contentView() {
            view.layoutSubtreeIfNeeded();
        }
    }

    fn note_front(&mut self) {
        let Some(front) = NSWorkspace::sharedWorkspace().frontmostApplication() else {
            self.previous = None;
            return;
        };
        let ours = NSRunningApplication::currentApplication();
        if front.isEqual(Some(&*ours)) {
            self.previous = None;
        } else {
            self.previous = Some(front);
        }
    }

    fn another_open(&self) -> bool {
        let Some(marker) = MainThreadMarker::new() else { return false };
        let ours = Retained::as_ptr(&self.window);
        let windows = NSApplication::sharedApplication(marker).windows();
        let mut index = 0;
        while index < windows.count() {
            let window = windows.objectAtIndex(index);
            index += 1;
            if Retained::as_ptr(&window) == ours || !window.isVisible() {
                continue;
            }
            if !window.styleMask().contains(NSWindowStyleMask::Titled) {
                continue;
            }
            let level = window.level();
            if level == NSNormalWindowLevel || level == NSFloatingWindowLevel {
                return true;
            }
        }
        false
    }

    pub(super) fn question_open(&self, app: &NSApplication) -> bool {
        let Some(key) = app.keyWindow() else { return false };
        if key.sheetParent().is_some() || key.parentWindow().is_some() {
            return true;
        }
        let key_ptr = Retained::as_ptr(&key);
        let sheets = self.window.sheets();
        let mut index = 0;
        while index < sheets.count() {
            let sheet = sheets.objectAtIndex(index);
            index += 1;
            if Retained::as_ptr(&sheet) == key_ptr {
                return true;
            }
        }
        false
    }

    fn leave_dock(&mut self) {
        self.holds_menu_bar = true;
        self.refresh_status();
        if let Some(marker) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(marker);
            let _ = app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        }
    }

    fn return_to_dock(&mut self) {
        if let Some(marker) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(marker);
            if app.activationPolicy() == NSApplicationActivationPolicy::Accessory {
                let _ = app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
            }
        }
        self.holds_menu_bar = false;
        self.refresh_status();
    }
}

/// Every app's windows on the active Space, front to back.
fn on_screen(marker: MainThreadMarker) -> Vec<isize> {
    NSWindow::windowNumbersWithOptions(NSWindowNumberListOptions::AllApplications, marker)
        .map(|numbers| numbers.iter().map(|number| number.integerValue()).collect())
        .unwrap_or_default()
}

/// ⌘H hid the app, and a hidden app's window does not come forward. The
/// summon brings it back without activating, so the panel stays the
/// non-activating overlay: key, while the app in front stays in front.
fn unhide_quietly() {
    let Some(marker) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(marker);
    if app.isHidden() {
        app.unhideWithoutActivation();
    }
}
