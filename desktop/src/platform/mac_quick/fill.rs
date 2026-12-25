//! AutoFill into the window. AppKit opens its list at the cursor of the
//! active app's key window, and says nothing where there is none. Neither is
//! so yet when an item is chosen: the menu Cordis draws is a window that has
//! the keyboard until it has closed, and a summoned window is key without its
//! app being active. So the choice waits for both; and until the fill is
//! over, neither turns the summon into the main window nor, when the
//! password list takes the keyboard, puts it away.

use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2::runtime::Sel;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace,
};

use super::{activate_app, try_with_mut};
use crate::platform::mac::later_by;

/// How long the keyboard may take to come back. Past it the choice is
/// forgotten: a list that opens at some later moment was not asked for.
const PATIENCE: Duration = Duration::from_secs(2);

/// How long after the window has the keyboard the item is sent. AppKit looks
/// at the field that got it, on turns of its own some 70 ms on, and puts away
/// the list of the one before: sent sooner, this one would go with it.
const SETTLED: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Fill {
    #[default]
    None,
    /// Chosen, and sent once the window has the keyboard.
    Waiting(Sel, Instant),
    /// AppKit's list is up, or was: until the window is key again.
    Open,
}

impl Fill {
    /// The window has settled with the keyboard, or `ready` is false: what
    /// to send at `now`, if it is still wanted.
    fn settled(self, ready: bool, now: Instant) -> (Self, Option<Sel>) {
        match self {
            Self::Waiting(_, since) if now.duration_since(since) > PATIENCE => (Self::None, None),
            Self::Waiting(action, _) if ready => (Self::Open, Some(action)),
            other => (other, None),
        }
    }

    /// The window has the keyboard again.
    pub(super) fn returned(self) -> Self {
        if self == Self::Open { Self::None } else { self }
    }

    /// The window lost the keyboard: to the fill, unless another app the
    /// person works in is in front.
    pub(super) fn lost_keyboard(self, elsewhere: bool) -> Self {
        if elsewhere { Self::None } else { self }
    }
}

/// Sends an AutoFill item's action to the window, once it can be filled.
pub(crate) fn fill(action: Sel) {
    try_with_mut(|quick| quick.fill = Fill::Waiting(action, Instant::now()));
    proceed();
}

/// The app became active or the window key, which a fill may wait for.
/// Whether one does.
pub(super) fn proceed() -> bool {
    let Some(marker) = MainThreadMarker::new() else { return false };
    let (mut waiting, mut key) = (false, false);
    try_with_mut(|quick| {
        waiting = matches!(quick.fill, Fill::Waiting(..));
        key = quick.window.isKeyWindow();
    });
    if !waiting {
        return false;
    }
    if !NSApplication::sharedApplication(marker).isActive() {
        // Outside the borrow: becoming active is reported back to it.
        activate_app();
    } else if key {
        later_by(SETTLED, settle);
    }
    true
}

fn settle() {
    let Some(marker) = MainThreadMarker::new() else { return };
    let active = NSApplication::sharedApplication(marker).isActive();
    let mut wanted = None;
    try_with_mut(|quick| {
        let ready = active && quick.window.isKeyWindow();
        (quick.fill, wanted) = quick.fill.settled(ready, Instant::now());
    });
    if let Some(action) = wanted {
        send(action);
    }
}

fn send(action: Sel) {
    let Some(marker) = MainThreadMarker::new() else { return };
    // SAFETY: the action is one AppKit gave an item of the Edit menu; it
    // takes the sender, and finds its own target.
    unsafe { NSApplication::sharedApplication(marker).sendAction_to_from(action, None, None) };
}

/// Whether the app in front is another one, with windows of its own: not
/// the system's password list or its question for a fingerprint.
pub(super) fn elsewhere() -> bool {
    NSWorkspace::sharedWorkspace().frontmostApplication().is_some_and(|front| {
        front.activationPolicy() == NSApplicationActivationPolicy::Regular
            && front != NSRunningApplication::currentApplication()
    })
}

#[cfg(test)]
mod tests {
    use objc2::sel;

    use super::*;

    #[test]
    fn a_fill_is_sent_once_the_window_has_the_keyboard() {
        let asked = Instant::now();
        let waiting = Fill::Waiting(sel!(fill:), asked);
        assert_eq!(waiting.settled(false, asked), (waiting, None), "the menu still has it");
        assert_eq!(waiting.settled(true, asked + PATIENCE), (Fill::Open, Some(sel!(fill:))));
        let late = asked + PATIENCE + Duration::from_millis(1);
        assert_eq!(waiting.settled(true, late), (Fill::None, None), "nobody expects it any more");
        assert_eq!(Fill::None.settled(true, asked), (Fill::None, None));
        assert_eq!(Fill::Open.settled(true, asked), (Fill::Open, None), "it is sent once");
    }

    #[test]
    fn a_fill_lasts_until_the_keyboard_is_back_or_the_person_leaves() {
        let waiting = Fill::Waiting(sel!(fill:), Instant::now());
        assert_eq!(Fill::Open.returned(), Fill::None);
        assert_eq!(waiting.returned(), waiting, "not sent yet");
        assert_eq!(Fill::Open.lost_keyboard(false), Fill::Open, "to the password list");
        assert_eq!(Fill::Open.lost_keyboard(true), Fill::None);
    }
}
