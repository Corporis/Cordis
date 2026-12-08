//! Grid layout: frame → draw list.
//!
//! This is the terminal-specific part spec §14 says we write. The hard and
//! generic parts — shaping, fallback, atlases, GPU submission — belong to
//! `cosmic-text` and `glyphon`. What happens here is where a run sits on the
//! grid, what colour it is, and which cells are not text at all.

use crate::draw::{BgRect, Cell, CursorQuad, DrawList, ImageQuad, Overlay, Rgba, TextRun};
use crate::frame::{Caret, Frame, RunStyle};
use crate::metrics::FontMetrics;
use crate::palette::Palette;
use crate::placement::{self, Placement};

/// Turns one frame into what to paint. No pointer marks.
pub fn prepare(frame: &Frame, metrics: &FontMetrics, palette: &Palette) -> DrawList {
    prepare_with_overlay(frame, metrics, palette, &Overlay::default())
}

/// Turns one frame, plus what the pointer is doing, into what to paint.
///
/// Stateless full-frame entry point. Native surfaces use `LayoutCache` to
/// rebuild only damaged rows with these same layout functions.
///
/// The overlay is the pointer's own marks: a selection and link underlines.
/// Both are just rects under the glyphs: what the selection's opacity
/// tints, and a 1px rule per row of a link.
pub fn prepare_with_overlay(
    frame: &Frame,
    metrics: &FontMetrics,
    palette: &Palette,
    overlay: &Overlay,
) -> DrawList {
    let mut list = DrawList { background: palette.background, ..DrawList::default() };

    // Visible columns is a clip, not a shrink: a run that starts inside is
    // drawn whole and clipped by the surface, which is what `TerminalView`
    // does with `context.clip`.
    let visible_columns = (metrics.columns_fitting(f32::MAX) as u32).min(frame.columns) as usize;
    let visible_rows = frame.lines.len().min(frame.rows as usize);

    for (index, row) in frame.lines.iter().take(visible_rows).enumerate() {
        append_row(&mut list, row, index, visible_columns, metrics, palette);
    }
    append_marks(&mut list, frame, metrics, palette, overlay);
    place_images(&mut list, frame, metrics);
    list
}

fn place_images(list: &mut DrawList, frame: &Frame, metrics: &FontMetrics) {
    let cell = [metrics.cell_width, metrics.line_height];
    let grid = [metrics.cells_width(frame.columns), metrics.cell_y(frame.rows)];
    // The engine accepts integer cell metrics. Scale back to the renderer's
    // metrics so an image fitted to cells uses the same grid as the text.
    let scale = cell.map(|dimension| dimension / dimension.round().max(1.0));
    for image in &frame.images {
        let mut quad = ImageQuad {
            rgba: image.rgba.clone(),
            pixel_size: image.pixel_size,
            bounds: [0.0; 4],
            uv: [0.0; 4],
            z: image.z,
        };
        for axis in 0..2 {
            let start =
                image.cell[axis] as f32 * cell[axis] + image.cell_offset[axis] as f32 * scale[axis];
            let length = image.size[axis] as f32 * scale[axis];
            let source_start = image.source[axis] as f32;
            let source_length = image.source[axis + 2] as f32;
            let extent = image.pixel_size[axis] as f32;
            if length <= 0.0 || source_length <= 0.0 || extent <= 0.0 {
                break;
            }
            let near = start.max(0.0);
            let far = (start + length).min(grid[axis]);
            quad.bounds[axis] = near;
            quad.bounds[axis + 2] = far;
            quad.uv[axis] = (source_start + source_length * ((near - start) / length)) / extent;
            quad.uv[axis + 2] = (source_start + source_length * ((far - start) / length)) / extent;
        }
        if quad.bounds[0] < quad.bounds[2] && quad.bounds[1] < quad.bounds[3] {
            list.images.push(quad);
        }
    }
}

fn append_row(
    list: &mut DrawList,
    row: &crate::Row,
    index: usize,
    columns: usize,
    metrics: &FontMetrics,
    palette: &Palette,
) {
    let y = metrics.cell_y(index as u32);
    let mut column = 0u32;

    for run in &row.runs {
        if column as usize >= columns {
            break;
        }

        let x = metrics.cell_x(column);
        let width = metrics.cells_width(run.columns.min(columns as u32 - column));

        let (foreground, background) = resolved(&run.style, palette);
        if let Some(color) = palette.cell_background(background) {
            list.rects.push(BgRect { x, y, width, height: metrics.line_height, color });
        }

        // Text present but not to be drawn: what a shell does while
        // reading a password. The background above is still painted, so
        // the cell does not become a hole in a highlighted region.
        if !run.style.hidden {
            let color = if run.style.dim { foreground.with_alpha(0.6) } else { foreground };
            let text = TextRun {
                font_size: metrics.size,
                cell_width: metrics.cell_width,
                x,
                y,
                width,
                height: metrics.line_height,
                text: run.text.clone(),
                color,
                bold: run.style.bold,
                italic: run.style.italic,
                underline: !matches!(run.style.underline, crate::frame::Underline::None),
                underline_color: run.style.underline_color.map(|paint| palette.resolve(paint)),
                strikethrough: run.style.strikethrough,
            };
            let visible = run.columns.min(columns as u32 - column);
            append_text(list, text, run.columns, visible, (column, index as u32), metrics);
        }

        column += run.columns;
    }
}

/// A run's text, with what [`crate::figures`] draws taken out of it and
/// drawn on the grid: the rest stays runs for the font, split around them.
/// A decorated run is left whole, so its underline is not broken.
fn append_text(
    list: &mut DrawList,
    run: TextRun,
    columns: u32,
    visible: u32,
    (column, row): (u32, u32),
    metrics: &FontMetrics,
) {
    use unicode_segmentation::UnicodeSegmentation;

    let graphemes = run.text.graphemes(true).count() as u32;
    let figured = !run.underline
        && !run.strikethrough
        && graphemes == columns
        && run.text.chars().any(crate::figures::is_figure);
    if !figured {
        push_text(list, run);
        return;
    }
    let top = metrics.cell_y(row).round() as i32;
    let bottom = metrics.cell_y(row + 1).round() as i32;
    let light = (metrics.cell_width / 8.0).round().max(1.0) as i32;
    let mut pending: Option<(u32, String)> = None;
    let flush = |list: &mut DrawList, pending: &mut Option<(u32, String)>, end: u32| {
        if let Some((start, text)) = pending.take() {
            push_text(
                list,
                TextRun {
                    x: metrics.cell_x(start),
                    width: metrics.cells_width(end - start),
                    text,
                    ..run.clone()
                },
            );
        }
    };
    for (offset, grapheme) in run.text.graphemes(true).enumerate() {
        let at = column + offset as u32;
        if offset as u32 >= visible {
            break;
        }
        let mut characters = grapheme.chars();
        let single = characters.next().filter(|_| characters.next().is_none());
        let cell = crate::figures::CellBox {
            left: metrics.cell_x(at).round() as i32,
            top,
            right: metrics.cell_x(at + 1).round() as i32,
            bottom,
        };
        if let Some(character) = single
            && crate::figures::draw(character, cell, light, run.color, &mut list.figures)
        {
            flush(list, &mut pending, at);
        } else {
            pending.get_or_insert_with(|| (at, String::new())).1.push_str(grapheme);
        }
    }
    flush(list, &mut pending, column + visible.min(graphemes));
}

/// A run for the font, unless it is only blank cells.
fn push_text(list: &mut DrawList, run: TextRun) {
    if !run.text.chars().all(char::is_whitespace) {
        list.texts.push(run);
    }
}

fn append_marks(
    list: &mut DrawList,
    frame: &Frame,
    metrics: &FontMetrics,
    palette: &Palette,
    overlay: &Overlay,
) {
    // Hidden is a shape as well as a flag: a full-screen program hides the
    // cursor constantly while redrawing, and drawing it anyway is how a
    // terminal ends up with a block flickering across the screen.
    if frame.cursor_visible && frame.cursor_shape != Caret::Hidden {
        // Whole pixels. A caret that starts between pixels reads as if it
        // has walked off the column the glyphs are in.
        let x = metrics.cell_x(frame.cursor_column).round();
        let y = metrics.cell_y(frame.cursor_row).round();
        let beam = (metrics.cell_width * 0.12).round().max(2.0).min(metrics.cell_width).max(1.0);
        let (width, height, offset_y) = match frame.cursor_shape {
            Caret::Block => (metrics.cell_width, metrics.line_height, 0.0),
            Caret::Underline => (metrics.cell_width, 2.0, metrics.line_height - 2.0),
            Caret::Beam => (beam, metrics.line_height, 0.0),
            Caret::Hidden => unreachable!("checked above"),
        };
        // A block stays translucent so the glyph under it can still be read.
        // A beam or underline is the caret itself, and a washed one looks
        // like it is sitting beside the column rather than in it.
        let alpha = if frame.cursor_shape == Caret::Block { 0.85 } else { 1.0 };
        let color = palette.cursor.with_alpha(alpha);
        list.cursor = Some(CursorQuad {
            x,
            y: (y + offset_y).round(),
            width,
            height,
            // Blended rather than filled, so the character underneath stays
            // readable inside a block cursor without drawing it twice.
            color,
            shape: frame.cursor_shape,
        });
    }

    // Pointer marks last among the rects so a selection sits over a cell
    // background and under the glyphs.
    push_overlay(list, metrics, overlay, frame.columns);
}

/// Per-surface row geometry. Pointer marks and the caret are always current;
/// an empty damage set never prevents a newly attached surface from drawing.
#[derive(Default)]
pub(crate) struct LayoutCache {
    configuration: Option<(u32, u32, FontMetrics, Palette)>,
    rows: Vec<DrawList>,
}

impl LayoutCache {
    pub fn invalidate(&mut self) {
        self.configuration = None;
    }

    /// The grid at the corner: what the tests compare against.
    #[cfg(test)]
    pub fn prepare(
        &mut self,
        frame: &Frame,
        metrics: &FontMetrics,
        palette: &Palette,
        overlay: &Overlay,
        dirty: Option<&[u32]>,
    ) -> DrawList {
        self.prepare_placed(frame, metrics, palette, overlay, dirty, None)
    }

    /// The same frame, placed on a surface and with its edge backgrounds
    /// carried to the surface's edges (`placement`). Across, the grid is
    /// centred; down, it rests on the bottom edge. `None` draws the grid
    /// at the corner with nothing round it.
    pub fn prepare_placed(
        &mut self,
        frame: &Frame,
        metrics: &FontMetrics,
        palette: &Palette,
        overlay: &Overlay,
        dirty: Option<&[u32]>,
        placement: Option<Placement>,
    ) -> DrawList {
        let configuration = (frame.columns, frame.rows, *metrics, palette.clone());
        let full = self.configuration.as_ref() != Some(&configuration) || dirty.is_none();
        self.configuration = Some(configuration);
        let count = frame.lines.len().min(frame.rows as usize);
        self.rows.truncate(count);
        for (index, row) in frame.lines.iter().take(count).enumerate() {
            if full
                || index >= self.rows.len()
                || dirty.is_some_and(|rows| rows.contains(&(index as u32)))
            {
                let mut list = DrawList::default();
                append_row(
                    &mut list,
                    row,
                    index,
                    frame.columns.min(1000) as usize,
                    metrics,
                    palette,
                );
                if index < self.rows.len() {
                    self.rows[index] = list;
                } else {
                    self.rows.push(list);
                }
            }
        }
        let mut list = DrawList { background: palette.background, ..Default::default() };
        for row in &self.rows {
            list.rects.extend_from_slice(&row.rects);
            list.texts.extend_from_slice(&row.texts);
            list.figures.extend_from_slice(&row.figures);
        }
        let grid = (metrics.cells_width(frame.columns), metrics.cell_y(frame.rows));
        let origin = placement.map(|placed| placed.origin(grid.0, grid.1));
        if let (Some(placed), Some(origin)) = (placement, origin) {
            let complete = self.rows.len() == frame.rows as usize;
            list.rects.extend(placement::extensions(&self.rows, grid, origin, &placed, complete));
        }
        append_marks(&mut list, frame, metrics, palette, overlay);
        place_images(&mut list, frame, metrics);
        if let Some((x, y)) = origin {
            list.translate(x, y);
        }
        list
    }
}

/// Search matches, the selection and link underlines, as rects under the glyphs.
fn push_overlay(list: &mut DrawList, metrics: &FontMetrics, overlay: &Overlay, columns: u32) {
    let marks = overlay
        .found
        .iter()
        .map(|span| (span, overlay.found_color))
        .chain(overlay.chosen.iter().map(|span| (span, overlay.chosen_color)));
    for (span, color) in marks {
        let end = span.end.min(columns);
        if end <= span.start {
            continue;
        }
        list.rects.push(BgRect {
            x: metrics.cell_x(span.start),
            y: metrics.cell_y(span.row),
            width: metrics.cells_width(end - span.start),
            height: metrics.line_height,
            color,
        });
    }

    if let Some((anchor, focus)) = overlay.selection {
        for row in selection_rows(anchor, focus) {
            let (start, end) = selection_columns(anchor, focus, row, columns);
            if end <= start {
                continue;
            }
            list.rects.push(BgRect {
                x: metrics.cell_x(start),
                y: metrics.cell_y(row),
                width: metrics.cells_width(end - start),
                height: metrics.line_height,
                color: overlay.selection_color,
            });
        }
    }

    if let (Some((anchor, focus)), Some(color)) = (overlay.selection, overlay.handles) {
        push_handles(list, metrics, anchor, focus, color);
    }

    // A 1px rule at each row's baseline, the same for every kind of link.
    for span in &overlay.link_underlines {
        list.rects.push(BgRect {
            x: metrics.cell_x(span.start),
            y: metrics.cell_y(span.row) + metrics.line_height - 1.0,
            width: metrics.cells_width(span.end.saturating_sub(span.start)),
            height: 1.0,
            color: overlay.link_color,
        });
    }
}

/// A bar at each end of the selection, and a knob on it: above the first
/// cell, below the last.
fn push_handles(
    list: &mut DrawList,
    metrics: &FontMetrics,
    anchor: Cell,
    focus: Cell,
    color: Rgba,
) {
    let reversed = (focus.row, focus.column) < (anchor.row, anchor.column);
    let (first, last) = if reversed { (focus, anchor) } else { (anchor, focus) };
    let bar = (metrics.cell_width * 0.15).round().max(2.0);
    let knob = crate::draw::knob_size(metrics);
    let rows = [first.row, last.row];
    for ((x, knob_y), row) in crate::draw::handle_knobs(metrics, first, last).into_iter().zip(rows)
    {
        list.rects.push(BgRect {
            x: x - bar / 2.0,
            y: metrics.cell_y(row),
            width: bar,
            height: metrics.line_height,
            color,
        });
        list.rects.push(BgRect {
            x: x - knob / 2.0,
            y: knob_y - knob / 2.0,
            width: knob,
            height: knob,
            color,
        });
    }
}

fn selection_rows(anchor: Cell, focus: Cell) -> impl Iterator<Item = u32> {
    let top = anchor.row.min(focus.row);
    let bottom = anchor.row.max(focus.row);
    top..=bottom
}

/// The columns a selection covers on `row`. `end` is exclusive and clamped
/// to the grid: a drag that runs off the right edge selects to the edge,
/// not past it.
fn selection_columns(anchor: Cell, focus: Cell, row: u32, columns: u32) -> (u32, u32) {
    let (left, right) = if anchor.row == focus.row {
        (anchor.column.min(focus.column), anchor.column.max(focus.column) + 1)
    } else if row == anchor.row {
        if focus.row > anchor.row { (anchor.column, columns) } else { (0, anchor.column + 1) }
    } else if row == focus.row {
        if focus.row > anchor.row { (0, focus.column + 1) } else { (focus.column, columns) }
    } else {
        (0, columns)
    };
    (left.min(columns), right.min(columns))
}

/// Foreground and background as this renderer draws them.
///
/// `inverse` is a flag rather than pre-swapped colours so that a renderer can
/// decide; this one decides by swapping, which is what a terminal does.
fn resolved(style: &RunStyle, palette: &Palette) -> (Rgba, Rgba) {
    let foreground = palette.resolve(style.foreground);
    let background = palette.resolve(style.background);
    // Background alpha controls the window surface. Once inverse video uses
    // that color as ink, it must be opaque or reverse-video text disappears.
    if style.inverse { (background.with_alpha(1.0), foreground) } else { (foreground, background) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Name, Paint, Row, Run, RunStyle};

    fn metrics() -> FontMetrics {
        FontMetrics::from_advances(13.0, 8.0, 16.0, 16.0)
    }

    fn one_row(runs: Vec<Run>) -> Frame {
        Frame {
            columns: runs.iter().map(|r| r.columns).sum(),
            rows: 1,
            cursor_row: 0,
            cursor_column: 0,
            cursor_shape: Caret::Hidden,
            cursor_visible: false,
            alternate_screen: false,
            viewport_offset: 0,
            history_lines: 0,
            title: String::new(),
            lines: vec![Row { runs }],
            images: Vec::new(),
        }
    }

    fn styled(text: &str, columns: u32) -> Run {
        Run { text: text.to_string(), columns, style: RunStyle::default() }
    }

    #[test]
    fn damage_cache_matches_full_layout_and_does_not_rebuild_clean_rows() {
        let mut frame = one_row(vec![styled("hello", 5)]);
        frame.rows = 2;
        frame.lines.push(Row { runs: vec![styled("world", 5)] });
        let mut cache = LayoutCache::default();
        let palette = Palette::dark();
        let overlay = Overlay::default();
        assert_eq!(
            cache.prepare(&frame, &metrics(), &palette, &overlay, Some(&[])),
            prepare(&frame, &metrics(), &palette)
        );
        // Damage belongs to the cached surface: an unmarked row is reused.
        frame.lines[0].runs[0].text = "other".into();
        let cached = cache.prepare(&frame, &metrics(), &palette, &overlay, Some(&[]));
        assert_eq!(cached.texts[0].text, "hello");
        assert_eq!(
            cache.prepare(&frame, &metrics(), &palette, &overlay, Some(&[0])),
            prepare(&frame, &metrics(), &palette)
        );
        frame.cursor_visible = true;
        frame.cursor_shape = Caret::Block;
        let cursor = cache.prepare(&frame, &metrics(), &palette, &overlay, Some(&[]));
        assert_eq!(cursor.texts.len(), 2, "caret is never submitted as another text glyph");
        assert!(cursor.cursor.is_some());
        assert_eq!(
            cache.prepare(&frame, &metrics(), &Palette::light(), &overlay, Some(&[])),
            prepare(&frame, &metrics(), &Palette::light())
        );
        frame.lines.clear();
        assert!(cache.prepare(&frame, &metrics(), &palette, &overlay, Some(&[])).texts.is_empty());
    }

    #[test]
    fn an_overflowing_run_is_clipped_to_the_column_count() {
        let mut frame = one_row(vec![styled("abcdef", 6)]);
        frame.columns = 4;
        let list = prepare(&frame, &metrics(), &Palette::dark());
        assert_eq!(list.texts.len(), 1);
        assert_eq!(list.texts[0].width, 4.0 * metrics().cell_width);
    }

    /// Box drawing is drawn on the grid; the text round it stays runs for
    /// the font, each at its own columns.
    #[test]
    fn figures_are_taken_out_of_a_run_and_drawn_on_the_grid() {
        let list = prepare(&one_row(vec![styled("ab─│cd", 6)]), &metrics(), &Palette::dark());
        let texts: Vec<_> = list.texts.iter().map(|run| (run.text.as_str(), run.x)).collect();
        assert_eq!(texts, [("ab", 0.0), ("cd", 4.0 * 8.0)]);
        assert_eq!(list.texts[1].width, 2.0 * 8.0);
        assert!(!list.figures.is_empty());
        assert!(list.figures.iter().all(|rect| rect.x >= 16.0 && rect.x + rect.width <= 32.0));
        assert!(list.rects.is_empty(), "a figure is not a cell background");

        let mut underlined = styled("a─b", 3);
        underlined.style.underline = crate::frame::Underline::Single;
        let list = prepare(&one_row(vec![underlined]), &metrics(), &Palette::dark());
        assert_eq!(list.texts.len(), 1, "an underlined run stays whole");
        assert!(list.figures.is_empty());

        let mut hidden = styled("──", 2);
        hidden.style.hidden = true;
        assert!(prepare(&one_row(vec![hidden]), &metrics(), &Palette::dark()).is_empty());
    }

    #[test]
    fn own_background_becomes_a_rect() {
        let mut run = styled("hi", 2);
        run.style.background = Paint::Named(Name::Red);
        let list = prepare(&one_row(vec![run]), &metrics(), &Palette::dark());
        assert_eq!(list.rects.len(), 1);
        assert_eq!(list.rects[0].color, Palette::dark().normal[1]);
        assert_eq!(list.texts.len(), 1);
    }

    #[test]
    fn inverse_swaps_colours() {
        let mut run = styled("x", 1);
        run.style.inverse = true;
        for alpha in [0.0, 0.5, 1.0] {
            let mut palette = Palette::dark();
            palette.background = palette.background.with_alpha(alpha);
            let list = prepare(&one_row(vec![run.clone()]), &metrics(), &palette);
            assert_eq!(list.texts[0].color, palette.background.with_alpha(1.0));
            assert_eq!(list.rects[0].color, palette.foreground);
        }
    }

    #[test]
    fn hidden_text_keeps_its_background() {
        let mut run = styled("secret", 6);
        run.style.hidden = true;
        run.style.background = Paint::Named(Name::Blue);
        let list = prepare(&one_row(vec![run]), &metrics(), &Palette::dark());
        assert_eq!(list.rects.len(), 1, "the cell must not become a hole");
        assert!(list.texts.is_empty());
    }

    fn cell(column: u32, row: u32) -> Cell {
        Cell { column, row }
    }

    #[test]
    fn a_selection_crosses_rows() {
        let frame = Frame {
            columns: 10,
            rows: 3,
            cursor_row: 0,
            cursor_column: 0,
            cursor_shape: Caret::Hidden,
            cursor_visible: false,
            alternate_screen: false,
            viewport_offset: 0,
            history_lines: 0,
            title: String::new(),
            lines: vec![
                Row { runs: vec![styled("aaaaaaaaaa", 10)] },
                Row { runs: vec![styled("bbbbbbbbbb", 10)] },
                Row { runs: vec![styled("cccccccccc", 10)] },
            ],
            images: Vec::new(),
        };
        let overlay = Overlay {
            // From (8, 0) to (2, 2): three rows, partial first and last.
            selection: Some((cell(8, 0), cell(2, 2))),
            selection_color: Rgba::new(1.0, 1.0, 1.0, 0.12),
            ..Overlay::default()
        };
        let list = prepare_with_overlay(&frame, &metrics(), &Palette::dark(), &overlay);
        let rects: Vec<_> =
            list.rects.iter().filter(|r| (r.color.alpha - 0.12).abs() < 1e-6).collect();
        assert_eq!(rects.len(), 3, "one rect per row");
        assert_eq!(rects[0].width, 2.0 * 8.0, "columns 8..end on the first row");
        assert_eq!(rects[1].width, 10.0 * 8.0, "the middle row is whole");
        assert_eq!(rects[2].x, 0.0, "the last row starts at the left edge");
    }

    #[test]
    fn handles_mark_the_selection_s_ends_above_the_first_and_below_the_last() {
        let frame = one_row(vec![styled("select me", 10)]);
        let handle = Rgba::new(0.0, 0.5, 1.0, 1.0);
        let overlay = Overlay {
            // Given end first: the handles still go in reading order.
            selection: Some((cell(5, 0), cell(2, 0))),
            handles: Some(handle),
            ..Overlay::default()
        };
        let metrics = metrics();
        let list = prepare_with_overlay(&frame, &metrics, &Palette::dark(), &overlay);
        let marks: Vec<_> = list.rects.iter().filter(|r| r.color == handle).collect();
        assert_eq!(marks.len(), 4, "a bar and a knob at each end");
        let [start, end] = crate::draw::handle_knobs(&metrics, cell(2, 0), cell(5, 0));
        assert_eq!(start.0, 2.0 * 8.0, "the first knob on the first cell's left edge");
        assert!(start.1 < 0.0, "above the row");
        assert_eq!(end.0, 6.0 * 8.0, "the last knob on the last cell's right edge");
        assert!(end.1 > metrics.line_height, "below the row");
        let without = Overlay { handles: None, ..overlay };
        let plain = prepare_with_overlay(&frame, &metrics, &Palette::dark(), &without);
        assert!(plain.rects.iter().all(|r| r.color != handle));
    }

    #[test]
    fn matches_are_filled_and_the_chosen_one_over_them() {
        let frame = one_row(vec![styled("ab ab ab", 10)]);
        let found = Rgba::new(1.0, 0.8, 0.0, 0.3);
        let chosen = Rgba::new(1.0, 0.5, 0.0, 0.6);
        let overlay = Overlay {
            found: vec![
                crate::draw::CellSpan { row: 0, start: 0, end: 2 },
                crate::draw::CellSpan { row: 0, start: 6, end: 12 },
            ],
            chosen: vec![crate::draw::CellSpan { row: 0, start: 3, end: 5 }],
            found_color: found,
            chosen_color: chosen,
            ..Overlay::default()
        };
        let list = prepare_with_overlay(&frame, &metrics(), &Palette::dark(), &overlay);
        let marked: Vec<_> =
            list.rects.iter().filter(|r| r.color == found || r.color == chosen).collect();
        assert_eq!(marked.len(), 3);
        assert_eq!(marked[1].width, 4.0 * 8.0, "a span past the last column is cut");
        assert_eq!(marked[2].color, chosen, "the chosen match is filled last");
        assert_eq!(marked[2].x, 3.0 * 8.0);
    }
}
