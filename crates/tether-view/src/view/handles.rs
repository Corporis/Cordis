//! Selection handles on a touch screen: a finger cannot shift-click, so a
//! selection shows a knob at each end (drawn by the renderer's overlay),
//! and a drag that starts on one moves that end while the other stays.

use tether_core::ScreenFrame;
use tether_render::{Cell, handle_knobs};

use super::TerminalView;
use crate::selection::{self, Kind, Point, Selection};

/// Whether this view is on a touch screen, where a selection shows handles.
pub(super) const TOUCH: bool = cfg!(target_os = "ios");
/// How far from a knob's centre a finger still takes it, in points.
const REACH: f32 = 28.0;

/// A handle a finger holds: the end that stays, and where the moving end
/// is, in this view's points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Grab {
    fixed: Point,
    at: (f32, f32),
}

/// The first and last cell `chosen` covers in `frame`: what the renderer
/// tints and puts the handles on.
pub(super) fn ends(chosen: Selection, frame: &ScreenFrame) -> Option<(Cell, Cell)> {
    let spans = selection::spans(chosen, frame);
    let (first, last) = (spans.first()?, spans.last()?);
    Some((
        Cell { column: first.start as u32, row: first.row as u32 },
        Cell { column: (last.end - 1) as u32, row: last.row as u32 },
    ))
}

/// Which knob, if either, a finger at `at` takes: the nearer, within reach.
fn grabbed(knobs: [(f32, f32); 2], at: (f32, f32)) -> Option<usize> {
    let distance = |(x, y): (f32, f32)| (x - at.0).hypot(y - at.1);
    let nearer = usize::from(distance(knobs[1]) < distance(knobs[0]));
    (distance(knobs[nearer]) <= REACH).then_some(nearer)
}

impl TerminalView {
    /// The handle under a finger set down at `at`, if the selection shows
    /// handles and one is there.
    pub(super) fn grab_handle(&self, at: (f32, f32)) -> Option<Grab> {
        if !TOUCH {
            return None;
        }
        let (first, last) = ends(self.selection?, self.frame.as_ref()?)?;
        let metrics = self.grid.metrics.as_ref()?;
        let (left, top) = self.grid.origin(metrics);
        let scale = self.grid.scale;
        let knobs = handle_knobs(metrics, first, last)
            .map(|(x, y)| ((left + x) / scale, (top + y) / scale));
        let (moving, fixed) = match grabbed(knobs, at)? {
            0 => (first, last),
            _ => (last, first),
        };
        let cell = self.grid.cell_area(moving.row, moving.column)?;
        let point = |cell: Cell| Point::new(cell.row as usize, cell.column as usize);
        Some(Grab {
            fixed: point(fixed),
            at: (cell.x + cell.width / 2.0, cell.y + cell.height / 2.0),
        })
    }

    /// The held end moved by `(dx, dy)` points: the selection runs from the
    /// end that stays to the cell under it now.
    pub(super) fn drag_handle(&mut self, grab: Grab, dx: f32, dy: f32) -> Grab {
        let at = (grab.at.0 + dx, grab.at.1 + dy);
        let (row, column) = self.grid.cell_at(at.0, at.1);
        self.highlight(Kind::Character, grab.fixed, Point::new(row.into(), column.into()));
        Grab { at, ..grab }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finger_takes_the_nearer_knob_within_reach() {
        let knobs = [(10.0, 0.0), (90.0, 40.0)];
        assert_eq!(grabbed(knobs, (12.0, 4.0)), Some(0));
        assert_eq!(grabbed(knobs, (85.0, 50.0)), Some(1));
        assert_eq!(grabbed(knobs, (50.0, 20.0)), None, "between them is a scroll");
        assert_eq!(grabbed(knobs, (10.0, 27.0)), Some(0), "a fingertip's reach");
    }
}
