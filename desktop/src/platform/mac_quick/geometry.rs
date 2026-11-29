//! Frames and screens: AppKit's rectangles and the plain ones `quick` reasons about.

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSFloatingWindowLevel, NSNormalWindowLevel, NSScreen, NSWindowLevel};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use tether_desktop_core::quick::{self, Frame};
use tether_ui::Chrome;

pub(super) fn mouse_screen(marker: MainThreadMarker) -> Option<Retained<NSScreen>> {
    let point = NSEvent::mouseLocation();
    let screens = NSScreen::screens(marker);
    let mut index = 0;
    while index < screens.count() {
        let screen = screens.objectAtIndex(index);
        index += 1;
        if contains(point, screen.frame()) {
            return Some(screen);
        }
    }
    None
}

fn contains(point: NSPoint, frame: NSRect) -> bool {
    point.x >= frame.origin.x
        && point.y >= frame.origin.y
        && point.x < frame.origin.x + frame.size.width
        && point.y < frame.origin.y + frame.size.height
}

/// Every display's visible frame.
pub(super) fn screens(marker: MainThreadMarker) -> Vec<Frame> {
    NSScreen::screens(marker).iter().map(|screen| frame_of(screen.visibleFrame())).collect()
}

pub(super) fn frame_of(rect: NSRect) -> Frame {
    Frame { x: rect.origin.x, y: rect.origin.y, width: rect.size.width, height: rect.size.height }
}

pub(super) fn ns_rect(frame: Frame) -> NSRect {
    NSRect::new(NSPoint::new(frame.x, frame.y), NSSize::new(frame.width, frame.height))
}

pub(super) fn minimum_size() -> NSSize {
    NSSize::new(f64::from(Chrome::WINDOW_MIN_WIDTH), quick::MIN_HEIGHT)
}

pub(super) fn level_of(on_top: bool) -> NSWindowLevel {
    if on_top { NSFloatingWindowLevel } else { NSNormalWindowLevel }
}
