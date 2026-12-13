//! The selected horizontal tab, drawn as VS Code's panel draws it: a folder
//! tab whose outline rises out of the strip's bottom line, filled with the
//! terminal's own background, so tab and terminal read as one sheet. The
//! rest of the strip is washed a shade off it, and its bottom line opens
//! where the tab stands.
//!
//! The tab paints its outline and any fill needed over the workspace.
//! The titlebar leaves the tab's shape out of its wash and bottom line.
//! The tab records its shape through [`Opening`] during prepaint.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Background, Bounds, ContentMask, PathBuilder, Pixels, Rgba, Window, canvas, linear_color_stop,
    linear_gradient, point, prelude::*, px, size,
};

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

/// Where the selected tab stands this frame.
#[derive(Clone, Default)]
pub(super) struct Opening {
    strip: Rc<Cell<Option<Bounds<Pixels>>>>,
    last: Rc<Cell<Option<Shape>>>,
    slide: Option<(Shape, f32)>,
    /// The shape and whether it shares the workspace backdrop.
    tab: Rc<Cell<Option<(Shape, bool)>>>,
}

struct Cutout {
    shape: Shape,
    clip: Option<Bounds<Pixels>>,
}

impl Opening {
    pub(super) fn new(last: Rc<Cell<Option<Shape>>>, slide: Option<(Shape, f32)>) -> Self {
        Self { last, slide, ..Default::default() }
    }

    fn cutout(&self) -> Option<Cutout> {
        let strip = self.strip.get()?;
        let (shape, shares_backdrop) = self.tab.get()?;
        let tolerance = if shares_backdrop { px(0.0) } else { px(0.5) };
        if px(shape.left) >= strip.left() - tolerance
            && px(shape.right) <= strip.right() + tolerance
        {
            return Some(Cutout { shape, clip: None });
        }
        // A glass tab needs the wash removed through its visible portion.
        let left = px(shape.left).max(strip.left());
        let right = px(shape.right).min(strip.right());
        (shares_backdrop && left < right).then_some(Cutout { shape, clip: Some(strip) })
    }

    /// Records the scrolling strip's own box. It sits in the strip's
    /// unscrolled wrapper, so scrolling does not move it.
    pub(super) fn strip_probe(&self, fill: SelectedTabFill, line: Rgba) -> impl IntoElement {
        let strip = self.strip.clone();
        let tab = self.tab.clone();
        let fill = match fill {
            SelectedTabFill::Surface(color) => Some(color.into()),
            SelectedTabFill::Backdrop(tint) => {
                // Hold the tint behind the glyphs and fade it to clear before the
                // tab reaches the terminal. The strip's wash still has a cutout.
                (tint.a > 0.0).then(|| {
                    linear_gradient(
                        180.0,
                        linear_color_stop(tint, 0.70),
                        linear_color_stop(tint.alpha(0.0), 0.94),
                    )
                })
            }
        };
        // Paint beneath every face, including those crossed during a switch.
        canvas(
            move |bounds, _, _| strip.set(Some(bounds)),
            move |bounds, (), window, _| {
                let Some((shape, shares_backdrop)) = tab.get() else { return };
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    if let Some(fill) = fill {
                        let mut inside = PathBuilder::fill();
                        shape.close_inside(&mut inside);
                        // Leave the foot out of the gradient to keep its dither off
                        // the row that joins the terminal.
                        let clip = shares_backdrop.then(|| ContentMask {
                            bounds: Bounds::new(
                                bounds.origin,
                                size(bounds.size.width, bounds.size.height - px(1.5)),
                            ),
                        });
                        window.with_content_mask(clip, |window| paint_path(window, inside, fill));
                    }
                    paint_path(window, shape.outline(), line);
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

pub(super) enum SelectedTabFill {
    Surface(Rgba),
    Backdrop(Rgba),
}

/// Measure the destination without moving the chip's hit targets.
pub(super) fn selected_tab(opening: &Opening, shares_backdrop: bool) -> impl IntoElement {
    let opening = opening.clone();
    canvas(
        move |bounds, _, _| {
            let mut shape = Shape::of(bounds);
            if let Some((from, t)) = opening.slide {
                shape.left = from.left + (shape.left - from.left) * t;
                shape.right = from.right + (shape.right - from.right) * t;
            }
            opening.last.set(Some(shape));
            opening.tab.set(Some((shape, shares_backdrop)));
        },
        |_, (), _, _| {},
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
            let cutout = opening.cutout();
            let clip = cutout
                .as_ref()
                .and_then(|cutout| cutout.clip)
                .map(|strip| bounds.intersect(&strip));
            if let Some(clip) = clip {
                paint_sides(window, bounds, clip.left(), clip.right(), wash);
            }
            let mut washed = PathBuilder::fill();
            let (left, right) = (bounds.left(), bounds.right());
            let (top, bottom) = (bounds.top(), bounds.bottom());
            washed.add_polygon(
                &[point(left, top), point(right, top), point(right, bottom), point(left, bottom)],
                true,
            );
            // Even-odd: the tab's inside, traced again, is a hole in the wash.
            if let Some(cutout) = &cutout {
                cutout.shape.close_inside(&mut washed);
            }
            window.with_content_mask(clip.map(|bounds| ContentMask { bounds }), |window| {
                paint_path(window, washed, wash);
            });
            let rule_top = bottom - px(Chrome::HAIRLINE);
            let visible = clip.unwrap_or(bounds);
            let gap = cutout.map(|cutout| {
                (
                    px(cutout.shape.left).max(visible.left()),
                    px(cutout.shape.right).min(visible.right()),
                )
            });
            let (gap_left, gap_right) = gap.unwrap_or((right, right));
            let rule =
                Bounds::new(point(left, rule_top), size(bounds.size.width, px(Chrome::HAIRLINE)));
            paint_sides(window, rule, gap_left, gap_right, line);
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn paint_sides(
    window: &mut Window,
    band: Bounds<Pixels>,
    left: Pixels,
    right: Pixels,
    color: Rgba,
) {
    for (from, to) in [(band.left(), left), (right, band.right())] {
        if to > from {
            let side = Bounds::new(point(from, band.top()), size(to - from, band.size.height));
            window.paint_quad(gpui::fill(side, color));
        }
    }
}

fn paint_path(window: &mut Window, path: PathBuilder, color: impl Into<Background>) {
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
        let strip = Bounds::new(point(px(10.0), px(0.0)), size(px(300.0), px(32.0)));
        opening.strip.set(Some(strip));
        opening.tab.set(Some((shape(120.0, 27.0), false)));
        assert!(opening.cutout().unwrap().clip.is_none());
        opening.tab.set(Some((Shape { left: 0.0, ..shape(120.0, 27.0) }, false)));
        assert!(opening.cutout().is_none());
    }

    #[test]
    fn a_scrolled_glass_tab_cuts_out_only_within_the_strip() {
        let opening = Opening::default();
        let strip = Bounds::new(point(px(10.0), px(0.0)), size(px(300.0), px(32.0)));
        opening.strip.set(Some(strip));
        for (left, right) in [(0.0, 80.0), (260.0, 340.0)] {
            let shape = Shape { left, right, top: 5.0, bottom: 32.0 };
            opening.tab.set(Some((shape, true)));
            let cutout = opening.cutout().unwrap();
            assert_eq!(cutout.shape, shape);
            assert_eq!(cutout.clip, Some(strip));
        }
        let hidden = Shape { left: -80.0, right: 10.0, top: 5.0, bottom: 32.0 };
        opening.tab.set(Some((hidden, true)));
        assert!(opening.cutout().is_none());
    }
}
