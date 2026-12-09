//! Which Option key is down: AppKit says, GPUI does not.

use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;

/// `NX_DEVICELALTKEYMASK` and `NX_DEVICERALTKEYMASK`: the device-dependent
/// bits of an event's modifier flags, below the ones AppKit names.
const LEFT_OPTION: usize = 0x20;
const RIGHT_OPTION: usize = 0x40;

/// The Option keys held in the event AppKit is dispatching — the key being
/// handled, since GPUI hands it over before returning. Neither, off the
/// main thread or with no event.
pub(crate) fn option_sides() -> (bool, bool) {
    let Some(main) = MainThreadMarker::new() else { return (false, false) };
    let Some(event) = NSApplication::sharedApplication(main).currentEvent() else {
        return (false, false);
    };
    let flags = event.modifierFlags().0;
    (flags & LEFT_OPTION != 0, flags & RIGHT_OPTION != 0)
}
