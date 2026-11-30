//! The child surface a terminal view draws into: what only a platform has.

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod mac_preedit;
#[cfg(not(any(target_os = "macos", windows)))]
mod unsupported;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub use mac::ChildSurface;
#[cfg(not(any(target_os = "macos", windows)))]
pub use unsupported::ChildSurface;
#[cfg(windows)]
pub use windows::ChildSurface;

use crate::model::grid::Area;

/// The part of `hole` that lies on `terminal`, in points from the
/// terminal's top left. A point of slack, so a device-pixel border does not
/// leave a sliver of terminal over the hole's edge.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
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
