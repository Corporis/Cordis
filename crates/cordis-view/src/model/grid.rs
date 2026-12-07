//! Where the grid sits on its surface, and which cell a point is.
//!
//! Points are the view's own, from its top left; sizes handed to the
//! renderer are physical pixels. The renderer centres the grid across the
//! width and rests it on the bottom edge, so a status line meets the window.

use cordis_render::FontMetrics;

const MAX_COLUMNS: f32 = 1000.0;
const MAX_ROWS: f32 = 500.0;

/// A rectangle in the view's points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl From<gpui::Bounds<gpui::Pixels>> for Area {
    fn from(bounds: gpui::Bounds<gpui::Pixels>) -> Self {
        Self {
            x: bounds.origin.x.into(),
            y: bounds.origin.y.into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
        }
    }
}

/// The surface the grid is laid out on, and the grid laid out.
#[derive(Clone, Debug)]
pub(crate) struct Grid {
    /// The cell, once the surface has measured its face.
    pub metrics: Option<FontMetrics>,
    pub scale: f32,
    /// The surface, in physical pixels.
    pub pixels: (u32, u32),
    /// The least margin at the sides, in points.
    pub padding: f32,
    /// Columns and rows.
    pub size: (u16, u16),
    /// A cell's whole pixels, as the session was last told.
    pub cell: Option<[u32; 2]>,
}

impl Default for Grid {
    fn default() -> Self {
        Self { metrics: None, scale: 1.0, pixels: (0, 0), padding: 0.0, size: (0, 0), cell: None }
    }
}

impl Grid {
    /// A terminal row in points, which a precise (trackpad) delta is divided by.
    pub(crate) fn line_points(&self) -> Option<f32> {
        let line = self.metrics.as_ref()?.line_height / self.scale;
        (line > 0.0).then_some(line)
    }

    /// Columns across what the side margins leave; rows down the whole
    /// height, so the last row meets the edge below. `None` before a measure.
    pub(crate) fn fitted(&self) -> Option<(u16, u16)> {
        let metrics = self.metrics.as_ref()?;
        let margin = self.padding * self.scale * 2.0;
        Some((
            fitted(self.pixels.0 as f32 - margin, metrics.cell_width, MAX_COLUMNS),
            fitted(self.pixels.1 as f32, metrics.line_height, MAX_ROWS),
        ))
    }

    /// The cell under a point, clamped to the grid.
    pub(crate) fn cell_at(&self, x: f32, y: f32) -> (u16, u16) {
        let Some((row, column)) = self.cell_offset(x, y) else { return (0, 0) };
        let (columns, rows) = self.size;
        let column = column.floor().clamp(0.0, f32::from(columns.max(1) - 1));
        let row = row.floor().clamp(0.0, f32::from(rows.max(1) - 1));
        (row as u16, column as u16)
    }

    /// The cell under a point, or `None` off the grid (`cell(at:)`).
    pub(crate) fn cell_within(&self, x: f32, y: f32) -> Option<(u16, u16)> {
        let (row, column) = self.cell_offset(x, y)?;
        let (columns, rows) = self.size;
        let inside =
            (0.0..f32::from(columns)).contains(&column) && (0.0..f32::from(rows)).contains(&row);
        inside.then(|| (row.floor() as u16, column.floor() as u16))
    }

    /// The cell at `row` and `column`, in points.
    pub(crate) fn cell_area(&self, row: u32, column: u32) -> Option<Area> {
        let metrics = self.metrics.as_ref()?;
        let (left, top) = self.origin(metrics);
        Some(Area {
            x: (left + column as f32 * metrics.cell_width) / self.scale,
            y: (top + row as f32 * metrics.line_height) / self.scale,
            width: metrics.cell_width / self.scale,
            height: metrics.line_height / self.scale,
        })
    }

    /// Fractional row and column.
    fn cell_offset(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let metrics = self.metrics.as_ref()?;
        let (left, top) = self.origin(metrics);
        let px = x * self.scale - left;
        let py = y * self.scale - top;
        Some((py / metrics.line_height, px / metrics.cell_width))
    }

    /// The grid's top left on the surface, in pixels.
    pub(crate) fn origin(&self, metrics: &FontMetrics) -> (f32, f32) {
        let (columns, rows) = self.size;
        let inset = self.padding * self.scale;
        let spare = self.pixels.0 as f32 - 2.0 * inset - f32::from(columns) * metrics.cell_width;
        (
            inset + (spare.max(0.0) / 2.0).floor(),
            (self.pixels.1 as f32 - f32::from(rows) * metrics.line_height).max(0.0),
        )
    }
}

fn fitted(extent: f32, pitch: f32, cap: f32) -> u16 {
    if pitch <= 0.0 || !extent.is_finite() {
        return 1;
    }
    (extent / pitch).floor().clamp(1.0, cap) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 10×20 pixel cell at 2×, on a 230×100 point view with 5 points of
    /// padding: 44 columns, 10 rows.
    fn grid() -> Grid {
        let metrics = FontMetrics::from_advances(26.0, 10.0, 20.0, 20.0);
        let mut grid = Grid {
            metrics: Some(metrics),
            scale: 2.0,
            pixels: (460, 200),
            padding: 5.0,
            size: (0, 0),
            cell: None,
        };
        grid.size = grid.fitted().unwrap();
        grid
    }

    #[test]
    fn the_grid_fits_between_the_side_margins_and_down_the_whole_height() {
        assert_eq!(grid().size, (44, 10));
        assert_eq!(Grid::default().fitted(), None);
        assert_eq!(fitted(5.0, 10.0, MAX_COLUMNS), 1);
        assert_eq!(fitted(f32::INFINITY, 10.0, MAX_COLUMNS), 1);
    }

    #[test]
    fn a_point_is_the_cell_under_it_centred_and_resting_on_the_bottom() {
        let grid = grid();
        // The inset is 10px and the spare 0: column 0 starts at 5 points.
        assert_eq!(grid.cell_within(5.0, 0.0), Some((0, 0)));
        assert_eq!(grid.cell_within(4.0, 0.0), None);
        assert_eq!(grid.cell_within(10.1, 10.1), Some((1, 1)));
        assert_eq!(grid.cell_at(1000.0, 1000.0), (9, 43));
        assert_eq!(grid.cell_at(-5.0, -5.0), (0, 0));
        let caret = grid.cell_area(1, 2).unwrap();
        assert_eq!(caret, Area { x: 15.0, y: 10.0, width: 5.0, height: 10.0 });
        assert_eq!(grid.line_points(), Some(10.0));
    }
}
