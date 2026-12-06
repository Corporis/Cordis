//! The selected horizontal tab, drawn as VS Code's panel draws it: a folder
//! tab whose outline rises out of the strip's bottom line, filled with the
//! terminal's own background, so tab and terminal read as one sheet. The
//! rest of the strip is washed a shade off it, and its bottom line opens
//! where the tab stands.
//!
//! The tab paints its own fill and outline. The titlebar paints the wash and
//! the bottom line, leaving the tab's shape out: over glass the tab's fill is
//! translucent, and nothing of the strip may show through it. The tab says
//! where it was laid out through [`Opening`], which prepaint fills before
//! anything paints.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Bounds, PathBuilder, Pixels, Rgba, Window, canvas, point, prelude::*, px, size};

use cordis_ui::Chrome;

/// Kappa: how far a cubic's handles reach along a quarter circle's tangents.
const KAPPA: f32 = 0.552_284_7;

/// The selected tab's box in window points, fillets included: `left` and
/// `right` are where its outline leaves the bottom line, `bottom` that
/// line's lower edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shape {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Point {
    x: f32,
    y: f32,
}

/// One stretch of the outline: straight to `from`, then a quarter round
/// past `corner` to `to`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Turn {
    from: Point,
    corner: Point,
    to: Point,
}

impl Shape {
    fn of(bounds: Bounds<Pixels>) -> Self {
        Self {
            left: f32::from(bounds.left()),
            right: f32::from(bounds.right()),
            top: f32::from(bounds.top()),
            bottom: f32::from(bounds.bottom()),
        }
    }

    /// The top corners' radius: [`Chrome::TAB_RADIUS`], or less on a tab
    /// too narrow or too short for it.
    fn radius(&self) -> f32 {
        let width = self.right - self.left - 2.0 * Chrome::TAB_FILLET - 1.0;
        let height = self.bottom - self.top - Chrome::TAB_FILLET - 1.0;
        Chrome::TAB_RADIUS.min(width / 2.0).min(height).max(0.0)
    }

    /// The outline, on the centres of its one-point stroke, from where it
    /// leaves the bottom line on the left to where it rejoins it on the right.
    fn turns(&self) -> (Point, [Turn; 4], Point) {
        let base = self.bottom - 0.5;
        let top = self.top + 0.5;
        let fillet = Chrome::TAB_FILLET;
        let (near, far) = (self.left + fillet + 0.5, self.right - fillet - 0.5);
        let radius = self.radius();
        let at = |x, y| Point { x, y };
        let turns = [
            Turn { from: at(self.left, base), corner: at(near, base), to: at(near, base - fillet) },
            Turn {
                from: at(near, top + radius),
                corner: at(near, top),
                to: at(near + radius, top),
            },
            Turn { from: at(far - radius, top), corner: at(far, top), to: at(far, top + radius) },
            Turn { from: at(far, base - fillet), corner: at(far, base), to: at(self.right, base) },
        ];
        (at(self.left, base), turns, at(self.right, base))
    }

    fn trace(&self, path: &mut PathBuilder) {
        let (start, turns, _) = self.turns();
        path.move_to(start.into());
        for turn in turns {
            path.line_to(turn.from.into());
            let reach = |end: Point| Point {
                x: end.x + KAPPA * (turn.corner.x - end.x),
                y: end.y + KAPPA * (turn.corner.y - end.y),
            };
            path.cubic_bezier_to(turn.to.into(), reach(turn.from).into(), reach(turn.to).into());
        }
    }

    /// The outline, open along the bottom line.
    fn outline(&self) -> PathBuilder {
        let mut path = PathBuilder::stroke(px(Chrome::HAIRLINE));
        self.trace(&mut path);
        path
    }

    /// The tab's inside, down to the strip's lower edge, as a closed sub-path.
    fn close_inside(&self, path: &mut PathBuilder) {
        self.trace(path);
        path.line_to(Point { x: self.right, y: self.bottom }.into());
        path.line_to(Point { x: self.left, y: self.bottom }.into());
        path.close();
    }
}

impl From<Point> for gpui::Point<Pixels> {
    fn from(at: Point) -> Self {
        point(px(at.x), px(at.y))
    }
}

/// Where the selected tab stands this frame, when the whole of it is in view.
#[derive(Clone, Default)]
pub(super) struct Opening {
    strip: Rc<Cell<Option<Shape>>>,
    tab: Rc<Cell<Option<Shape>>>,
}

impl Opening {
    /// The tab, unless the strip has scrolled part of it out of sight: then
    /// the strip is drawn whole and the tab, clipped, over it.
    fn shape(&self) -> Option<Shape> {
        let (strip, tab) = (self.strip.get()?, self.tab.get()?);
        (tab.left >= strip.left - 0.5 && tab.right <= strip.right + 0.5).then_some(tab)
    }

    /// Records the scrolling strip's own box. It sits in the strip's
    /// unscrolled wrapper, so scrolling does not move it.
    pub(super) fn strip_probe(&self) -> impl IntoElement {
        let strip = self.strip.clone();
        canvas(move |bounds, _, _| strip.set(Some(Shape::of(bounds))), |_, (), _, _| {})
            .absolute()
            .top_0()
            .left_0()
            .size_full()
    }
}

/// The selected tab's own fill and outline, wider than its chip by a fillet
/// on each side.
pub(super) fn selected_tab(opening: &Opening, fill: Rgba, line: Rgba) -> impl IntoElement {
    let tab = opening.tab.clone();
    canvas(
        move |bounds, _, _| {
            let shape = Shape::of(bounds);
            tab.set(Some(shape));
            shape
        },
        move |_, shape, window, _| {
            let mut inside = PathBuilder::fill();
            shape.close_inside(&mut inside);
            paint_path(window, inside, fill);
            paint_path(window, shape.outline(), line);
        },
    )
    .absolute()
    .top_0()
    .bottom_0()
    .left(px(-Chrome::TAB_FILLET))
    .right(px(-Chrome::TAB_FILLET))
}

/// The strip's wash and bottom line, both open where the selected tab stands.
pub(super) fn strip_ground(opening: &Opening, wash: Rgba, line: Rgba) -> impl IntoElement {
    let opening = opening.clone();
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let shape = opening.shape();
            let mut washed = PathBuilder::fill();
            let (left, right) = (bounds.left(), bounds.right());
            let (top, bottom) = (bounds.top(), bounds.bottom());
            washed.add_polygon(
                &[point(left, top), point(right, top), point(right, bottom), point(left, bottom)],
                true,
            );
            // Even-odd: the tab's inside, traced again, is a hole in the wash.
            if let Some(shape) = shape {
                shape.close_inside(&mut washed);
            }
            paint_path(window, washed, wash);
            let rule_top = bottom - px(Chrome::HAIRLINE);
            let gap = shape.map(|shape| (px(shape.left), px(shape.right)));
            let (gap_left, gap_right) = gap.unwrap_or((right, right));
            for (from, to) in [(left, gap_left), (gap_right, right)] {
                if to > from {
                    let rule =
                        Bounds::new(point(from, rule_top), size(to - from, px(Chrome::HAIRLINE)));
                    window.paint_quad(gpui::fill(rule, line));
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn paint_path(window: &mut Window, path: PathBuilder, color: Rgba) {
    match path.build() {
        Ok(path) => window.paint_path(path, color),
        Err(error) => tracing::warn!(?error, "the tab strip's shape could not be drawn"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(width: f32, height: f32) -> Shape {
        Shape { left: 10.0, right: 10.0 + width, top: 5.0, bottom: 5.0 + height }
    }

    #[test]
    fn a_roomy_tab_has_its_full_corners() {
        assert_eq!(shape(120.0, 27.0).radius(), Chrome::TAB_RADIUS);
    }

    #[test]
    fn a_narrow_or_short_tab_rounds_less_and_never_inverts() {
        assert!(shape(20.0, 27.0).radius() < Chrome::TAB_RADIUS);
        assert!(shape(120.0, 9.0).radius() < Chrome::TAB_RADIUS);
        assert_eq!(shape(4.0, 2.0).radius(), 0.0);
    }

    #[test]
    fn the_outline_leaves_and_rejoins_the_bottom_line_at_the_box_edges() {
        let tab = shape(120.0, 27.0);
        let (start, turns, end) = tab.turns();
        let line = tab.bottom - Chrome::HAIRLINE / 2.0;
        assert_eq!((start.x, start.y), (tab.left, line));
        assert_eq!((end.x, end.y), (tab.right, line));
        assert_eq!(turns[3].to, end);
        // The sides stand a fillet in from the box, and the top runs on its edge.
        assert_eq!(turns[0].to.x, tab.left + Chrome::TAB_FILLET + 0.5);
        assert_eq!(turns[3].from.x, tab.right - Chrome::TAB_FILLET - 0.5);
        assert_eq!(turns[1].to.y, tab.top + 0.5);
    }

    #[test]
    fn the_outline_runs_left_to_right_without_doubling_back() {
        let (start, turns, end) = shape(120.0, 27.0).turns();
        let xs: Vec<f32> = std::iter::once(start.x)
            .chain(turns.iter().flat_map(|turn| [turn.from.x, turn.to.x]))
            .chain(std::iter::once(end.x))
            .collect();
        assert!(xs.windows(2).all(|pair| pair[0] <= pair[1]), "{xs:?}");
    }

    #[test]
    fn a_tab_partly_scrolled_away_leaves_the_strip_whole() {
        let opening = Opening::default();
        opening.strip.set(Some(shape(300.0, 32.0)));
        opening.tab.set(Some(shape(120.0, 27.0)));
        assert!(opening.shape().is_some());
        opening.tab.set(Some(Shape { left: 0.0, ..shape(120.0, 27.0) }));
        assert_eq!(opening.shape(), None);
    }
}
