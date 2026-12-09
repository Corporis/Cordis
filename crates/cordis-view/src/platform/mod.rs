//! The child surface a terminal view draws into: what only a platform has.

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple;
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple_preedit;
#[cfg(target_os = "macos")]
mod mac_keys;
#[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
mod unsupported;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) mod windows_wheel;

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use apple::ChildSurface;
#[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
pub use unsupported::ChildSurface;
#[cfg(windows)]
pub use windows::{ChildSurface, SurfaceClip, snap_device_bounds};

#[cfg(any(test, target_os = "macos", target_os = "ios"))]
use crate::model::grid::Area;

/// The part of `hole` that lies on `terminal`, in points from the
/// terminal's top left. A point of slack, so a device-pixel border does not
/// leave a sliver of terminal over the hole's edge.
#[cfg(any(test, target_os = "macos", target_os = "ios"))]
fn clip_hole(terminal: Area, hole: Area) -> Option<Area> {
    const PAD: f32 = 1.0;
    let x0 = terminal.x.max(hole.x - PAD);
    let y0 = terminal.y.max(hole.y - PAD);
    let x1 = (terminal.x + terminal.width).min(hole.x + hole.width + PAD);
    let y1 = (terminal.y + terminal.height).min(hole.y + hole.height + PAD);
    let (width, height) = (x1 - x0, y1 - y0);
    (width > 0.0 && height > 0.0).then_some(Area {
        x: x0 - terminal.x,
        y: y0 - terminal.y,
        width,
        height,
    })
}

/// The software keyboard's language, when this platform has one to ask.
#[cfg(target_os = "ios")]
pub(crate) fn keyboard_language() -> Option<String> {
    let main = objc2::MainThreadMarker::new()?;
    // The responder's own `textInputMode` is GPUI's view, not ours to reach;
    // the current mode is the same keyboard, and UIKit still answers it.
    #[allow(deprecated)]
    let mode = objc2_ui_kit::UITextInputMode::currentInputMode(main)?;
    mode.primaryLanguage().map(|language| language.to_string())
}

#[cfg(not(target_os = "ios"))]
pub(crate) fn keyboard_language() -> Option<String> {
    None
}

/// Which Option (Alt) keys are down, left and right, in the key being
/// handled, where this platform says; neither where it does not.
#[cfg(target_os = "macos")]
pub(crate) use mac_keys::option_sides;

#[cfg(not(target_os = "macos"))]
pub(crate) fn option_sides() -> (bool, bool) {
    (false, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hole_is_the_padded_part_of_the_cover_on_the_terminal() {
        let terminal = Area { x: 100.0, y: 50.0, width: 400.0, height: 300.0 };
        let cover = Area { x: 0.0, y: 0.0, width: 200.0, height: 100.0 };
        let hole = clip_hole(terminal, cover).unwrap();
        assert_eq!((hole.x, hole.y, hole.width, hole.height), (0.0, 0.0, 101.0, 51.0));
        let apart = Area { x: 600.0, ..cover };
        assert!(clip_hole(terminal, apart).is_none());
    }
}
