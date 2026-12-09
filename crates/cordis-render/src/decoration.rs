//! Underlines and strikes, drawn on the grid at the primary face's own
//! position and thickness ([`FontMetrics`]).
//!
//! A run's line is drawn under the whole run, the cells [`crate::figures`]
//! draws included, so a figure in an underlined run is still drawn and the
//! line is still whole. Each style is its own shape: two lines, dots,
//! dashes, and the wave an editor draws under a misspelling or an error.

use crate::draw::{BgRect, Rgba};
use crate::frame::{RunStyle, Underline};
use crate::metrics::FontMetrics;

/// Where a run's lines go, and in what.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Span {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    /// The underline's colour.
    pub(crate) line: Rgba,
    /// The strike's colour: the text's.
    pub(crate) strike: Rgba,
}

pub(crate) fn draw(style: &RunStyle, span: Span, metrics: &FontMetrics, out: &mut Vec<BgRect>) {
    if span.width <= 0.0 {
        return;
    }
    let lines = metrics.lines();
    let height = metrics.line_height;
    let mut pen = Pen { span, cell: metrics.cell_width, out };
    let (top, thick) = (lines.underline, lines.underline_thickness);
    match style.underline {
        Underline::None => {}
        Underline::Single => pen.fill(0.0, span.width, top, thick, span.line),
        Underline::Double => {
            let first = top.min(height - 3.0 * thick).max(0.0);
            pen.fill(0.0, span.width, first, thick, span.line);
            pen.fill(0.0, span.width, first + 2.0 * thick, thick, span.line);
        }
        Underline::Dotted => pen.dotted(top, thick),
        Underline::Dashed => pen.dashed(top, thick),
        Underline::Curly => pen.curly(top, thick, height, metrics.size),
    }
    if style.strikethrough {
        pen.fill(0.0, span.width, lines.strike, lines.strike_thickness, span.strike);
    }
}

struct Pen<'a> {
    span: Span,
    cell: f32,
    out: &'a mut Vec<BgRect>,
}

impl Pen<'_> {
    /// From `left` to `right` across the run, `top` down the row, `height`
    /// tall, in whole pixels.
    fn fill(&mut self, left: f32, right: f32, top: f32, height: f32, color: Rgba) {
        self.fill_alpha(left, right, top, height, color, 1.0);
    }

    fn fill_alpha(
        &mut self,
        left: f32,
        right: f32,
        top: f32,
        height: f32,
        color: Rgba,
        alpha: f32,
    ) {
        let right = right.min(self.span.width);
        if right <= left || height <= 0.0 || alpha <= 0.0 {
            return;
        }
        self.out.push(BgRect {
            x: self.span.x + left,
            y: self.span.y + top,
            width: right - left,
            height,
            color: color.with_alpha(color.alpha * alpha),
        });
    }

    /// The cells of the run, as their left edges across it.
    fn cells(&self) -> Vec<f32> {
        let count = (self.span.width / self.cell).round().max(1.0) as u32;
        (0..count).map(|index| index as f32 * self.cell).collect()
    }

    fn dotted(&mut self, top: f32, thick: f32) {
        let dot = thick.max(2.0);
        let per_cell = (self.cell / (2.0 * dot)).floor().max(1.0);
        let step = self.cell / per_cell;
        for left in self.cells() {
            for index in 0..per_cell as u32 {
                let at = (left + index as f32 * step + (step - dot) / 2.0).round();
                self.fill(at, at + dot, top, thick, self.span.line);
            }
        }
    }

    fn dashed(&mut self, top: f32, thick: f32) {
        let inset = (self.cell / 6.0).round();
        for left in self.cells() {
            self.fill(left + inset, left + self.cell - inset, top, thick, self.span.line);
        }
    }

    /// A wave a cell long: each column of pixels as much of the stroke as
    /// covers it, the stroke as thick along the slope as on the flat.
    fn curly(&mut self, top: f32, thick: f32, height: f32, size: f32) {
        let amplitude = (size / 16.0).round().clamp(1.0, 4.0);
        let centre = (top + thick / 2.0).min(height - amplitude - thick / 2.0).max(amplitude);
        let columns = self.span.width.round() as i32;
        for x in 0..columns {
            let phase = std::f32::consts::TAU * (x as f32 + 0.5) / self.cell;
            let y = centre + amplitude * phase.sin();
            let slope = amplitude * std::f32::consts::TAU / self.cell * phase.cos();
            let half = thick / 2.0 * slope.hypot(1.0);
            let (low, high) = ((y - half).max(0.0), (y + half).min(height));
            let x = x as f32;
            let mut row = low.floor();
            while row < high {
                let covered = (high.min(row + 1.0) - low.max(row)).clamp(0.0, 1.0);
                if covered >= 1.0 {
                    // The rows covered whole, as one rect.
                    let full = high.floor().max(row + 1.0);
                    self.fill(x, x + 1.0, row, full - row, self.span.line);
                    row = full;
                    continue;
                }
                self.fill_alpha(x, x + 1.0, row, 1.0, self.span.line, covered);
                row += 1.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INK: Rgba = Rgba::new(1.0, 1.0, 1.0, 1.0);

    fn metrics() -> FontMetrics {
        FontMetrics::from_face(
            26.0,
            (15.6, 31.2),
            (24.1, 6.1, 0.0),
            Some((2.6, 1.6)),
            Some((-8.0, 1.6)),
        )
    }

    fn drawn(underline: Underline, strikethrough: bool) -> Vec<BgRect> {
        let style = RunStyle { underline, strikethrough, ..RunStyle::default() };
        let span = Span { x: 0.0, y: 30.0, width: 64.0, line: INK, strike: INK };
        let mut out = Vec::new();
        draw(&style, span, &metrics(), &mut out);
        out
    }

    /// Rows of the run that have any ink.
    fn rows(rects: &[BgRect]) -> Vec<i32> {
        let mut rows: Vec<i32> = rects
            .iter()
            .flat_map(|rect| (rect.y as i32)..(rect.y + rect.height).ceil() as i32)
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    }

    #[test]
    fn each_underline_style_is_its_own_shape() {
        let lines = metrics().lines();
        let single = drawn(Underline::Single, false);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].y, 30.0 + lines.underline, "at the face's own position");
        assert_eq!(single[0].height, lines.underline_thickness, "as thick as the face says");

        let double = drawn(Underline::Double, false);
        assert_eq!(double.len(), 2, "two lines");
        assert!(double[1].y >= double[0].y + 2.0 * double[0].height, "with a gap");

        let dotted = drawn(Underline::Dotted, false);
        let dashed = drawn(Underline::Dashed, false);
        assert!(dotted.len() > dashed.len() && dashed.len() >= 4, "dots, then dashes a cell");
        let covered = |rects: &[BgRect]| rects.iter().map(|rect| rect.width).sum::<f32>();
        assert!(covered(&dotted) < 64.0 && covered(&dashed) < 64.0, "with gaps");

        let curly = drawn(Underline::Curly, false);
        assert!(rows(&curly).len() as f32 > 2.0 * lines.underline_thickness, "it waves");
        assert!(curly.iter().all(|rect| rect.y >= 30.0 && rect.y + rect.height <= 30.0 + 31.0));
        assert!(curly.iter().all(|rect| rect.x >= 0.0 && rect.x + rect.width <= 64.0));
    }

    #[test]
    fn a_strike_is_drawn_through_the_text_at_the_face_s_position() {
        let strike = drawn(Underline::None, true);
        assert_eq!(strike.len(), 1);
        assert_eq!(strike[0].y, 30.0 + metrics().lines().strike);
        assert!(strike[0].y < 30.0 + metrics().lines().baseline, "above the baseline");
    }
}
