//! AutoFill into the window. AppKit fills only the active app's key
//! window, and a summoned window is key without its app being active: so
//! the app is made active first, and until the fill is over that neither
//! turns the summon into the main window nor, when the password list takes
//! the keyboard, puts it away.

use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2::runtime::Sel;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace,
};

use super::{activate_app, try_with_mut};
use crate::platform::mac::later;

/// How long the app may take to become active. Past it the choice is
/// forgotten: a list that opens at some later activation was not asked for.
const PATIENCE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Fill {
    #[default]
    None,
    /// Chosen, and sent once the app is active.
    Waiting(Sel, Instant),
    /// AppKit's list is up, or was: until the window is key again.
    Open,
}

impl Fill {
    /// The app became active at `now`: what to send, if it is still wanted.
    fn activated(self, now: Instant) -> (Self, Option<Sel>) {
        match self {
            Self::Waiting(action, since) if now.duration_since(since) <= PATIENCE => {
                (Self::Open, Some(action))
            }
            Self::Waiting(..) => (Self::None, None),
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

/// Sends an AutoFill item's action for whatever has the keyboard.
pub(crate) fn fill(action: Sel) {
    let Some(marker) = MainThreadMarker::new() else { return };
    if NSApplication::sharedApplication(marker).isActive() {
        try_with_mut(|quick| quick.fill = Fill::Open);
        send(action);
        return;
    }
    try_with_mut(|quick| quick.fill = Fill::Waiting(action, Instant::now()));
    // Outside the borrow: becoming active is reported back to it.
    activate_app();
}

/// The app became active. Whether that was for a fill.
pub(super) fn resume() -> bool {
    let mut wanted = None;
    try_with_mut(|quick| (quick.fill, wanted) = quick.fill.activated(Instant::now()));
    let Some(action) = wanted else { return false };
    later(move || send(action));
    true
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
    fn a_fill_is_sent_once_the_app_is_active() {
        let asked = Instant::now();
        let waiting = Fill::Waiting(sel!(fill:), asked);
        assert_eq!(waiting.activated(asked + PATIENCE), (Fill::Open, Some(sel!(fill:))));
        let late = asked + PATIENCE + Duration::from_millis(1);
        assert_eq!(waiting.activated(late), (Fill::None, None), "nobody expects it any more");
        assert_eq!(Fill::None.activated(asked), (Fill::None, None));
        assert_eq!(Fill::Open.activated(asked), (Fill::Open, None), "it is sent once");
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
