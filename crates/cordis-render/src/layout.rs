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

    let block = block_cursor(frame);
    for (index, row) in frame.lines.iter().take(visible_rows).enumerate() {
        let cursor = block.filter(|(row, _)| *row == index as u32).map(|(_, column)| column);
        append_row(&mut list, row, index, visible_columns, metrics, palette, cursor);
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
    cursor: Option<u32>,
) {
    let y = metrics.cell_y(index as u32);
    let mut column = 0u32;
    let columns = columns as u32;

    for run in &row.runs {
        if column >= columns {
            break;
        }

        let x = metrics.cell_x(column);
        let visible = run.columns.min(columns - column);
        let width = metrics.cells_width(visible);

        let (foreground, background) = resolved(&run.style, palette);
        if let Some(color) = palette.cell_background(background) {
            list.rects.push(BgRect { x, y, width, height: metrics.line_height, color });
        }

        // Text present but not to be drawn: what a shell does while
        // reading a password. The background above is still painted, so
        // the cell does not become a hole in a highlighted region.
        if !run.style.hidden {
            let color = if run.style.dim { foreground.with_alpha(0.6) } else { foreground };
            let template = TextRun {
                font_size: metrics.size,
                cell_width: metrics.cell_width,
                x,
                y,
                width,
                height: metrics.line_height,
                text: String::new(),
                columns: 0,
                boundaries: Vec::new(),
                baseline: metrics.lines().baseline,
                color,
                bold: run.style.bold,
                italic: run.style.italic,
            };
            let cells: Vec<std::ops::Range<usize>> = run.cells().collect();
            let per = (run.columns / cells.len().max(1) as u32).max(1);
            let place = Place { text: &run.text, per, end: columns, row: index as u32 };
            // The cell under a block caret is drawn on its own, in a colour
            // that reads on the caret.
            let under = cursor
                .filter(|cursor| (column..column + run.columns).contains(cursor))
                .map(|cursor| (((cursor - column) / per) as usize).min(cells.len()));
            match under {
                Some(at) if at < cells.len() => {
                    let ink =
                        TextRun { color: cursor_ink(palette, background), ..template.clone() };
                    let after = column + (at as u32 + 1) * per;
                    append_text(list, &template, &cells[..at], column, &place, metrics);
                    append_text(
                        list,
                        &ink,
                        &cells[at..=at],
                        column + at as u32 * per,
                        &place,
                        metrics,
                    );
                    append_text(list, &template, &cells[at + 1..], after, &place, metrics);
                }
                _ => append_text(list, &template, &cells, column, &place, metrics),
            }
            let line = run.style.underline_color.map_or(color, |paint| palette.resolve(paint));
            crate::decoration::draw(
                &run.style,
                crate::decoration::Span { x, y, width, line, strike: color },
                metrics,
                &mut list.figures,
            );
        }

        column += run.columns;
    }
}

/// What every fragment of one run shares: its text, the columns a cell of
/// it covers, the first column not shown, and its row.
struct Place<'a> {
    text: &'a str,
    per: u32,
    end: u32,
    row: u32,
}

/// `cells` of a run from `column`, with what [`crate::figures`] draws taken
/// out of them and drawn on the grid: the rest stays runs for the font,
/// split around them.
fn append_text(
    list: &mut DrawList,
    template: &TextRun,
    cells: &[std::ops::Range<usize>],
    column: u32,
    place: &Place<'_>,
    metrics: &FontMetrics,
) {
    let figured = place.per == 1
        && cells.iter().any(|cell| place.text[cell.clone()].chars().any(crate::figures::is_figure));
    if !figured {
        push_text(list, fragment(template, cells, column, place, metrics));
        return;
    }
    let top = metrics.cell_y(place.row).round() as i32;
    let bottom = metrics.cell_y(place.row + 1).round() as i32;
    let light = (metrics.cell_width / 8.0).round().max(1.0) as i32;
    let mut pending: Option<usize> = None;
    let flush = |list: &mut DrawList, pending: &mut Option<usize>, end: usize| {
        if let Some(start) = pending.take() {
            let at = column + start as u32 * place.per;
            push_text(list, fragment(template, &cells[start..end], at, place, metrics));
        }
    };
    for (offset, cell) in cells.iter().enumerate() {
        let at = column + offset as u32;
        if at >= place.end {
            flush(list, &mut pending, offset);
            return;
        }
        let mut characters = place.text[cell.clone()].chars();
        let single = characters.next().filter(|_| characters.next().is_none());
        let area = crate::figures::CellBox {
            left: metrics.cell_x(at).round() as i32,
            top,
            right: metrics.cell_x(at + 1).round() as i32,
            bottom,
        };
        if let Some(character) = single
            && crate::figures::draw(character, area, light, template.color, &mut list.figures)
        {
            flush(list, &mut pending, offset);
        } else {
            pending.get_or_insert(offset);
        }
    }
    flush(list, &mut pending, cells.len());
}

/// The run for the font of `cells`, from `column`: its own text, and its
/// cells' boundaries when one holds more than a character.
fn fragment(
    template: &TextRun,
    cells: &[std::ops::Range<usize>],
    column: u32,
    place: &Place<'_>,
    metrics: &FontMetrics,
) -> TextRun {
    let (Some(first), Some(last)) = (cells.first(), cells.last()) else {
        return TextRun { text: String::new(), ..template.clone() };
    };
    let text = &place.text[first.start..last.end];
    let single = cells.iter().all(|cell| place.text[cell.clone()].chars().count() == 1);
    let boundaries = if single {
        Vec::new()
    } else {
        cells.iter().map(|cell| (cell.start - first.start) as u32).collect()
    };
    let columns = cells.len() as u32 * place.per;
    TextRun {
        x: metrics.cell_x(column),
        width: metrics.cells_width(columns.min(place.end.saturating_sub(column))),
        text: text.to_owned(),
        columns,
        boundaries,
        ..template.clone()
    }
}

/// A run for the font, unless it is only blank cells.
fn push_text(list: &mut DrawList, run: TextRun) {
    if !run.text.chars().all(char::is_whitespace) {
        list.texts.push(run);
    }
}

/// The row and column of a block caret that is showing.
fn block_cursor(frame: &Frame) -> Option<(u32, u32)> {
    (frame.cursor_visible && frame.cursor_shape == Caret::Block)
        .then_some((frame.cursor_row, frame.cursor_column))
}

/// The first column and the width of the cell at `column` of `row`: two
/// columns for a wide character, whichever half was named.
fn cell_at(row: &crate::Row, column: u32) -> Option<(u32, u32)> {
    let mut start = 0;
    for run in &row.runs {
        if column < start + run.columns {
            let per = (run.columns / run.cells().count().max(1) as u32).max(1);
            return Some((start + (column - start) / per * per, per));
        }
        start += run.columns;
    }
    None
}

/// What the character under a block caret is drawn in: the cell's own
/// background, as Ghostty and kitty do, unless that is too near the
/// caret's colour to read, when it is black or white.
fn cursor_ink(palette: &Palette, background: Rgba) -> Rgba {
    let luminance = |color: Rgba| 0.2126 * color.red + 0.7152 * color.green + 0.0722 * color.blue;
    let cursor = luminance(palette.cursor);
    let ink = background.with_alpha(1.0);
    if (luminance(ink) - cursor).abs() >= 0.3 {
        ink
    } else if cursor > 0.5 {
        Rgba::new(0.0, 0.0, 0.0, 1.0)
    } else {
        Rgba::new(1.0, 1.0, 1.0, 1.0)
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
        let (column, columns) = frame
            .lines
            .get(frame.cursor_row as usize)
            .and_then(|row| cell_at(row, frame.cursor_column))
            .unwrap_or((frame.cursor_column, 1));
        let x = metrics.cell_x(column).round();
        let y = metrics.cell_y(frame.cursor_row).round();
        let beam = (metrics.cell_width * 0.12).round().max(2.0).min(metrics.cell_width).max(1.0);
        let (width, height, offset_y) = match frame.cursor_shape {
            // The whole cell, both columns of a wide one.
            Caret::Block => (metrics.cells_width(columns), metrics.line_height, 0.0),
            Caret::Underline => (metrics.cells_width(columns), 2.0, metrics.line_height - 2.0),
            Caret::Beam => (beam, metrics.line_height, 0.0),
            Caret::Hidden => unreachable!("checked above"),
        };
        // Opaque: a block is the cell's background while the caret is on
        // it, and the row draws its character again over it.
        list.cursor = Some(CursorQuad {
            x,
            y: (y + offset_y).round(),
            width,
            height,
            color: palette.cursor.with_alpha(1.0),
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
    /// Where the block caret was when the rows were drawn: its row draws
    /// the character under it in the caret's ink.
    cursor: Option<(u32, u32)>,
    /// Where the grid was placed: a new place moves every row's text.
    origin: Option<(f32, f32)>,
}

/// One row's texts in a cached draw list: which of its `texts` they are,
/// and whether the row was laid out again for this frame. A row that was
/// not holds the same runs, at the same place, as the frame before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextBand {
    pub(crate) texts: std::ops::Range<usize>,
    pub(crate) changed: bool,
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
        self.prepare_placed(frame, metrics, palette, overlay, dirty, None).0
    }

    /// The same frame, placed on a surface and with its edge backgrounds
    /// carried to the surface's edges (`placement`). Across, the grid is
    /// centred; down, it rests on the bottom edge. `None` draws the grid
    /// at the corner with nothing round it. Beside the list, each row's
    /// texts, and which rows changed ([`TextBand`]).
    pub fn prepare_placed(
        &mut self,
        frame: &Frame,
        metrics: &FontMetrics,
        palette: &Palette,
        overlay: &Overlay,
        dirty: Option<&[u32]>,
        placement: Option<Placement>,
    ) -> (DrawList, Vec<TextBand>) {
        let configuration = (frame.columns, frame.rows, *metrics, palette.clone());
        let grid = (metrics.cells_width(frame.columns), metrics.cell_y(frame.rows));
        let origin = placement.map(|placed| placed.origin(grid.0, grid.1));
        // Another grid, or the grid placed elsewhere: every row's texts
        // moved. No damage named only lays every row out again; a row whose
        // texts come out the same still holds them.
        let moved_grid =
            self.configuration.as_ref() != Some(&configuration) || origin != self.origin;
        let full = moved_grid || dirty.is_none();
        self.configuration = Some(configuration);
        self.origin = origin;
        let block = block_cursor(frame);
        let moved: Vec<u32> = if block == self.cursor {
            Vec::new()
        } else {
            [self.cursor, block].into_iter().flatten().map(|(row, _)| row).collect()
        };
        self.cursor = block;
        let count = frame.lines.len().min(frame.rows as usize);
        self.rows.truncate(count);
        // A row's texts changed: laid out again, and not to the same runs.
        // A program that rewrites a row as it was leaves its glyphs alone.
        let mut changed = vec![false; count];
        for (index, row) in frame.lines.iter().take(count).enumerate() {
            if full
                || index >= self.rows.len()
                || moved.contains(&(index as u32))
                || dirty.is_some_and(|rows| rows.contains(&(index as u32)))
            {
                let mut list = DrawList::default();
                let cursor = block.filter(|(row, _)| *row == index as u32).map(|(_, at)| at);
                append_row(
                    &mut list,
                    row,
                    index,
                    frame.columns.min(1000) as usize,
                    metrics,
                    palette,
                    cursor,
                );
                if index < self.rows.len() {
                    changed[index] = moved_grid || self.rows[index].texts != list.texts;
                    self.rows[index] = list;
                } else {
                    changed[index] = true;
                    self.rows.push(list);
                }
            }
        }
        let mut list = DrawList { background: palette.background, ..Default::default() };
        let mut bands = Vec::with_capacity(count);
        for (row, changed) in self.rows.iter().zip(changed) {
            list.rects.extend_from_slice(&row.rects);
            let start = list.texts.len();
            list.texts.extend_from_slice(&row.texts);
            bands.push(TextBand { texts: start..list.texts.len(), changed });
            list.figures.extend_from_slice(&row.figures);
        }
        if let (Some(placed), Some(origin)) = (placement, origin) {
            let complete = self.rows.len() == frame.rows as usize;
            list.rects.extend(placement::extensions(&self.rows, grid, origin, &placed, complete));
        }
        append_marks(&mut list, frame, metrics, palette, overlay);
        place_images(&mut list, frame, metrics);
        if let Some((x, y)) = origin {
            list.translate(x, y);
        }
        (list, bands)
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
        Run { text: text.to_string(), columns, style: RunStyle::default(), boundaries: Vec::new() }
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
        // A caret that moves redraws its rows, though no damage names them.
        let cursor = cache.prepare(&frame, &metrics(), &palette, &overlay, Some(&[]));
        assert_eq!(cursor, prepare(&frame, &metrics(), &palette));
        assert!(cursor.cursor.is_some());
        frame.cursor_row = 1;
        let moved = cache.prepare(&frame, &metrics(), &palette, &overlay, Some(&[]));
        assert_eq!(moved, prepare(&frame, &metrics(), &palette));
        assert_eq!(
            cache.prepare(&frame, &metrics(), &Palette::light(), &overlay, Some(&[])),
            prepare(&frame, &metrics(), &Palette::light())
        );
        frame.lines.clear();
        assert!(cache.prepare(&frame, &metrics(), &palette, &overlay, Some(&[])).texts.is_empty());
    }

    /// What the renderer keeps a row's glyphs by: which texts are the row's,
    /// and whether the row was laid out again.
    #[test]
    fn bands_name_each_row_s_texts_and_whether_it_changed() {
        let mut frame = one_row(vec![styled("hello", 5), styled("there", 5)]);
        frame.rows = 3;
        frame.lines.push(Row { runs: Vec::new() });
        frame.lines.push(Row { runs: vec![styled("world", 5)] });
        let mut cache = LayoutCache::default();
        let (palette, overlay) = (Palette::dark(), Overlay::default());
        let band = |texts: std::ops::Range<usize>, changed| TextBand { texts, changed };
        let mut prepare = |frame: &Frame, dirty: Option<&[u32]>, placement| {
            cache.prepare_placed(frame, &metrics(), &palette, &overlay, dirty, placement)
        };
        let (list, bands) = prepare(&frame, Some(&[]), None);
        assert_eq!(list.texts.len(), 3);
        assert_eq!(bands, [band(0..2, true), band(2..2, true), band(2..3, true)]);
        let (_, bands) = prepare(&frame, Some(&[2]), None);
        assert_eq!(bands, [band(0..2, false), band(2..2, false), band(2..3, false)], "as it was");
        frame.lines[2].runs[0].text = "words".into();
        let (_, bands) = prepare(&frame, Some(&[2]), None);
        assert_eq!(bands, [band(0..2, false), band(2..2, false), band(2..3, true)]);
        // A grid placed elsewhere moves every row's text.
        let placed = Placement { inset: 4.0, width: 400.0, height: 200.0 };
        let (_, bands) = prepare(&frame, Some(&[]), Some(placed));
        assert!(bands.iter().all(|band| band.changed));
        let (_, bands) = prepare(&frame, Some(&[]), Some(placed));
        assert!(bands.iter().all(|band| !band.changed));
        // No damage named lays every row out again: the rows are the same.
        let (_, bands) = prepare(&frame, None, Some(placed));
        assert!(bands.iter().all(|band| !band.changed));
        frame.lines[0].runs.pop();
        let (_, bands) = prepare(&frame, None, Some(placed));
        assert_eq!(bands, [band(0..1, true), band(1..1, false), band(1..2, false)]);
        let (_, bands) = prepare(&frame, None, Some(Placement { height: 300.0, ..placed }));
        assert!(bands.iter().all(|band| band.changed), "another place moves every row");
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

        // An underlined run still has its figures, and its line runs under
        // all of it, the figures' cells included.
        let mut underlined = styled("a─b", 3);
        underlined.style.underline = crate::frame::Underline::Single;
        let list = prepare(&one_row(vec![underlined]), &metrics(), &Palette::dark());
        let texts: Vec<_> = list.texts.iter().map(|run| run.text.as_str()).collect();
        assert_eq!(texts, ["a", "b"]);
        let line = metrics().lines().underline;
        assert!(list.figures.iter().any(|rect| rect.y == line && rect.width == 24.0));

        let mut hidden = styled("──", 2);
        hidden.style.hidden = true;
        assert!(prepare(&one_row(vec![hidden]), &metrics(), &Palette::dark()).is_empty());
    }

    /// A block is opaque, and the character under it is drawn again in a
    /// colour that reads on it; over a wide character it covers both columns.
    #[test]
    fn a_block_caret_is_opaque_and_its_character_is_drawn_to_read_on_it() {
        let palette = Palette::dark();
        let mut frame = one_row(vec![styled("ab", 2), styled("中", 2), styled("─", 1)]);
        frame.cursor_visible = true;
        frame.cursor_shape = Caret::Block;
        frame.cursor_column = 1;
        let list = prepare(&frame, &metrics(), &palette);
        let caret = list.cursor.expect("a caret");
        assert_eq!(caret.color.alpha, 1.0);
        assert_eq!((caret.x, caret.width), (8.0, 8.0));
        let texts: Vec<_> = list.texts.iter().map(|run| (run.text.as_str(), run.color)).collect();
        let ink = cursor_ink(&palette, palette.background);
        assert_eq!(texts, [("a", palette.foreground), ("b", ink), ("中", palette.foreground)]);
        assert_ne!(ink, palette.cursor);

        // The right half of 中 is still 中: the caret covers both columns.
        frame.cursor_column = 3;
        let list = prepare(&frame, &metrics(), &palette);
        let caret = list.cursor.expect("a caret");
        assert_eq!((caret.x, caret.width), (16.0, 16.0));
        assert!(list.texts.iter().any(|run| run.text == "中" && run.color == ink));

        // A figure under the caret is drawn in its ink too.
        frame.cursor_column = 4;
        let list = prepare(&frame, &metrics(), &palette);
        assert!(list.figures.iter().all(|rect| rect.color == ink));
    }

    /// Cells come from the run's boundaries: a combining mark keeps its
    /// letter's cell, and the text after it keeps its own columns.
    #[test]
    fn a_fragment_keeps_its_cells() {
        let mut run = styled("e\u{301}─x", 3);
        run.boundaries = vec![0, 3, 6];
        let list = prepare(&one_row(vec![run]), &metrics(), &Palette::dark());
        let texts: Vec<_> =
            list.texts.iter().map(|run| (run.text.as_str(), run.x, run.columns)).collect();
        assert_eq!(texts, [("e\u{301}", 0.0, 1), ("x", 16.0, 1)]);
        assert!(list.texts.iter().all(|run| run.boundaries.is_empty() || run.boundaries == [0]));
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
