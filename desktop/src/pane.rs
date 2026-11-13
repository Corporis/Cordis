//! One terminal: its session, its child surface, and the grid that fits it.
//!
//! The order is the Swift `TerminalGPUView`'s: capture the layer on the main
//! thread, initialize the device asynchronously, then measure, fit and draw.
//! Sizes handed to the renderer are physical pixels.

mod fonts;
mod look;

use std::sync::Arc;

use tether_desktop::appearance::{Colors, TerminalFonts};
use tether_desktop::quick::TerminalAppearance;
use tether_desktop::selection::{self, Selection};
use tether_ffi::{
    FontMetricsDto, FrameUpdate, KeyModifiers, LinkUnderlineDto, OverlayDto, PointerButton,
    PointerPhase, RenderSurface, RgbaDto, ScreenFrame, SelectionDto, Session, TerminalInput,
    TerminalLink,
};
use tether_ui::Rect;

pub(crate) use self::fonts::{faces as font_faces, import as import_font};
use self::look::srgb;
pub(crate) use self::look::{apply_window_look, glass, window_background};
use crate::platform::TerminalLayer;
use crate::pointer::Pointer;

const MAX_COLUMNS: f32 = 1000.0;
const MAX_ROWS: f32 = 500.0;
/// `UIStyle.textSelectionOpacity`: over glyphs, and still readable.
const TEXT_SELECTION_OPACITY: f32 = 0.40;

pub struct Pane {
    pub session: Arc<Session>,
    layer: TerminalLayer,
    surface: Option<Arc<RenderSurface>>,
    starting: bool,
    visible: bool,
    full_redraw: bool,
    appearance: TerminalAppearance,
    remeasure: bool,
    pub(crate) metrics: Option<FontMetricsDto>,
    pixels: (u32, u32),
    pub(crate) scale: f32,
    pub(crate) grid: (u16, u16),
    pub(crate) rect: Rect,
    /// Wheel travel short of a whole line, carried to the next event.
    carried: f32,
    /// The program in front of the shell, and the directory the shell
    /// reported: what the chip is named from (`refreshLabels`).
    pub command: Option<String>,
    pub directory: Option<String>,
    /// The highlighted cells, if any, and the press or drag in progress.
    pub(crate) selection: Option<Selection>,
    pub(crate) pointer: Pointer,
    /// The screen last drawn: what a selection is read from.
    pub(crate) frame: Option<ScreenFrame>,
    /// The cell and the detected link under the link modifier.
    pub(crate) hover_cell: Option<(u16, u16)>,
    pub(crate) hovered: Option<TerminalLink>,
    /// The overlay's colours: the accent, and the accent at `textSelectionOpacity`.
    accent: u32,
    /// Whether the window is dark, once it has been drawn.
    window_dark: Option<bool>,
    /// The colours the far side was last told.
    told: Option<Colors>,
    fonts: TerminalFonts,
    /// Frosted Glass's opacity while the window is see-through.
    glass: Option<f32>,
}

impl Pane {
    pub fn new(
        session: Arc<Session>,
        layer: TerminalLayer,
        accent: u32,
        appearance: TerminalAppearance,
    ) -> Self {
        let mut pane = Self::with(session, layer, accent, appearance);
        pane.fonts = fonts::chosen();
        pane.glass = look::glass(appearance);
        pane.apply_glass();
        pane.tell_palette();
        pane
    }

    fn with(
        session: Arc<Session>,
        layer: TerminalLayer,
        accent: u32,
        appearance: TerminalAppearance,
    ) -> Self {
        Self {
            session,
            layer,
            surface: None,
            starting: false,
            visible: false,
            full_redraw: true,
            appearance,
            remeasure: false,
            metrics: None,
            pixels: (0, 0),
            scale: 1.0,
            grid: (0, 0),
            rect: Rect { x: 0.0, y: 0.0, width: 0.0, height: 0.0 },
            carried: 0.0,
            command: None,
            directory: None,
            selection: None,
            pointer: Pointer::default(),
            frame: None,
            hover_cell: None,
            hovered: None,
            accent,
            window_dark: None,
            told: None,
            fonts: TerminalFonts::default(),
            glass: None,
        }
    }

    /// Settings changed. The faces are read with them: they are kept apart
    /// from `appearance`, which is copied into every pane.
    pub fn set_appearance(&mut self, appearance: TerminalAppearance) {
        let fonts = fonts::chosen();
        self.remeasure |= self.appearance.font_points != appearance.font_points
            || self.appearance.padding != appearance.padding
            || self.fonts != fonts;
        self.appearance = appearance;
        self.use_fonts(fonts);
        self.glass = look::glass(appearance);
        self.apply_glass();
        self.tell_palette();
        self.full_redraw = true;
    }

    /// Lays the surface over `rect`. Returns a surface to initialize the
    /// first time the pane has a size; the caller awaits it and hands it to
    /// [`Pane::ready`].
    pub fn place(&mut self, rect: Rect, scale: f32, visible: bool) -> Option<Arc<RenderSurface>> {
        let pixels = ((rect.width * scale).round() as u32, (rect.height * scale).round() as u32);
        let visible = visible && pixels.0 > 0 && pixels.1 > 0;
        let reappeared = visible && !self.visible;
        self.visible = visible;
        self.layer.place(rect, scale, visible);
        self.rect = rect;
        if !visible {
            return None;
        }
        let metrics_changed = self.scale != scale || self.remeasure;
        self.scale = scale;
        let resized = pixels != self.pixels;
        self.pixels = pixels;
        if let Some(surface) = self.surface.clone() {
            if metrics_changed {
                surface.set_grid_padding(f32::from(self.appearance.padding) * scale);
                self.metrics = self.measure(&surface);
                self.remeasure = false;
            }
            if resized {
                surface.resize(pixels.0, pixels.1);
            }
            if resized || metrics_changed {
                self.fit();
            }
            if resized || metrics_changed || reappeared {
                self.full_redraw = true;
                self.draw();
            }
            return None;
        }
        if self.starting {
            return None;
        }
        match RenderSurface::from_metal_layer(self.layer.handle()) {
            Ok(surface) => {
                self.starting = true;
                Some(surface)
            }
            Err(error) => {
                eprintln!("tether-desktop: terminal surface: {error}");
                None
            }
        }
    }

    /// Another tab is showing. The surface keeps its size.
    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.hover_cell = None;
        self.hovered = None;
        self.layer.hide();
        self.reveal(None);
    }

    /// `hole` is the host picker, in window points. The surface covers what
    /// GPUI draws inside its frame, so that rect has to stay clear.
    pub fn reveal(&self, hole: Option<Rect>) {
        self.layer.reveal(self.rect, hole);
    }

    pub fn pixels(&self) -> (u32, u32) {
        self.pixels
    }

    /// The surface finished initializing.
    pub fn ready(&mut self, surface: Arc<RenderSurface>) {
        self.starting = false;
        fonts::apply(&surface, &self.fonts);
        surface.set_grid_padding(f32::from(self.appearance.padding) * self.scale);
        self.remeasure = false;
        surface.resize(self.pixels.0, self.pixels.1);
        if let Some(metrics) = self.measure(&surface) {
            self.metrics = Some(metrics);
        }
        self.surface = Some(surface);
        self.apply_glass();
        self.fit();
    }

    pub fn failed(&mut self) {
        self.starting = false;
    }

    /// A terminal row in points, which a precise (trackpad) delta is divided by.
    pub fn line_points(&self) -> Option<f32> {
        let line = self.metrics.as_ref()?.line_height / self.scale;
        (line > 0.0).then_some(line)
    }

    /// Whole lines of wheel travel, positive toward history, carrying the rest.
    /// `None` until a line has accumulated, or when the grid is not ready.
    pub fn take_lines(&mut self, rows: f32) -> Option<i32> {
        if self.metrics.is_none() || !rows.is_finite() {
            return None;
        }
        self.carried += rows;
        let lines = self.carried.trunc();
        if lines == 0.0 {
            return None;
        }
        self.carried -= lines;
        Some(lines as i32)
    }

    /// The engine's positive is toward the live screen; `lines` is toward history.
    /// `local` (Shift) always scrolls this terminal's history.
    pub fn apply_wheel(&self, lines: i32, row: u16, column: u16, local: bool) {
        if let Err(error) = self.session.wheel(-lines, row, column, local) {
            eprintln!("tether-desktop: wheel: {error}");
        }
    }

    /// Reports the wheel to the program. At most three presses; positive goes back.
    pub fn report_wheel(&self, lines: i32, column: u16, row: u16) {
        report_wheel(&self.session, lines, column, row);
    }

    /// The cell under a window point, clamped to the grid.
    pub(crate) fn cell_at(&self, x: f32, y: f32) -> (u16, u16) {
        let Some((row, column)) = self.cell_offset(x, y) else { return (0, 0) };
        let (columns, rows) = self.grid;
        let column = column.floor().clamp(0.0, f32::from(columns.max(1) - 1));
        let row = row.floor().clamp(0.0, f32::from(rows.max(1) - 1));
        (row as u16, column as u16)
    }

    /// The cell under a window point, or `None` off the grid (`cell(at:)`).
    pub(crate) fn cell_within(&self, x: f32, y: f32) -> Option<(u16, u16)> {
        let (row, column) = self.cell_offset(x, y)?;
        let (columns, rows) = self.grid;
        let inside =
            (0.0..f32::from(columns)).contains(&column) && (0.0..f32::from(rows)).contains(&row);
        inside.then(|| (row.floor() as u16, column.floor() as u16))
    }

    pub(crate) fn link_location(&self, link: &TerminalLink) -> Option<tether_plugin::LinkLocation> {
        let frame = self.frame.as_ref().filter(|frame| frame.viewport_offset == 0)?;
        let span = link.spans.first()?;
        let row = usize::from(span.row);
        let fragment = selection::text(
            frame,
            Selection {
                anchor: selection::Point::new(row, usize::from(span.start)),
                head: selection::Point::new(row, usize::from(span.end.checked_sub(1)?)),
            },
        );
        Some(tether_plugin::LinkLocation {
            row: span.row,
            column: span.start,
            fragment,
            alternate_screen: frame.alternate_screen,
        })
    }

    /// The cursor's cell, in this terminal's points from its top left.
    pub(crate) fn caret(&self) -> Option<Rect> {
        let metrics = self.metrics.as_ref()?;
        let frame = self.frame.as_ref()?;
        let (left, top) = self.grid_origin(metrics);
        Some(Rect {
            x: (left + frame.cursor_column as f32 * metrics.cell_width) / self.scale,
            y: (top + frame.cursor_row as f32 * metrics.line_height) / self.scale,
            width: metrics.cell_width / self.scale,
            height: metrics.line_height / self.scale,
        })
    }

    /// The caret in window points, where an input method puts its candidates.
    pub(crate) fn caret_in_window(&self) -> Option<Rect> {
        let caret = self.caret()?;
        Some(Rect { x: caret.x + self.rect.x, y: caret.y + self.rect.y, ..caret })
    }

    /// The input method's composing text at the cursor. Empty hides it.
    pub fn preedit(&self, marked: &str) {
        let (Some(caret), Some(row)) = (self.caret(), self.line_points()) else { return };
        self.layer.preedit(marked, caret, row, self.scale);
    }

    /// Fractional row and column. The renderer centres the grid across the
    /// width and rests it on the bottom edge.
    fn cell_offset(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let metrics = self.metrics.as_ref()?;
        let (left, top) = self.grid_origin(metrics);
        let px = (x - self.rect.x) * self.scale - left;
        let py = (y - self.rect.y) * self.scale - top;
        Some((py / metrics.line_height, px / metrics.cell_width))
    }

    fn grid_origin(&self, metrics: &FontMetricsDto) -> (f32, f32) {
        let (columns, rows) = self.grid;
        let inset = f32::from(self.appearance.padding) * self.scale;
        let spare = self.pixels.0 as f32 - 2.0 * inset - f32::from(columns) * metrics.cell_width;
        (
            inset + (spare.max(0.0) / 2.0).floor(),
            (self.pixels.1 as f32 - f32::from(rows) * metrics.line_height).max(0.0),
        )
    }

    /// Reads what the chip is named from. True when it changed.
    pub fn refresh_labels(&mut self) -> bool {
        let command = crate::platform::foreground_command(self.session.local_process_id());
        let directory = self.session.working_directory();
        let changed = command != self.command || directory != self.directory;
        self.command = command;
        self.directory = directory;
        changed
    }

    /// What a program asked to copy (`OSC 52`) since the last wake. Taken
    /// even while another tab is showing, so showing this one later does
    /// not copy a stale one; given out only while this terminal is on
    /// screen. The engine refuses reads and oversized copies.
    pub fn take_copy(&self) -> Option<String> {
        self.session.take_clipboard().filter(|_| self.visible)
    }

    /// Draws the session's current screen.
    pub fn draw(&mut self) {
        if self.remeasure {
            return;
        }
        let Some(surface) = self.surface.clone().filter(|_| self.visible) else { return };
        let highlighted = self.selection.and_then(|_| self.frame.clone());
        let dirty = apply_update(&mut self.frame, self.session.update());
        let frame = self.frame.take().unwrap_or_else(|| self.session.frame());
        // A selection is cells of the viewport. Once they hold other text —
        // new output, a scroll, another width — it would highlight and copy that.
        if let Some(chosen) = self.selection
            && !highlighted.is_some_and(|before| selection_holds(&before, &frame, chosen))
        {
            self.selection = None;
        }
        if dirty.as_ref().is_none_or(|rows| !rows.is_empty()) {
            self.hovered = self.hover_cell.and_then(|cell| self.link_at_cell(cell));
        }
        let overlay = self.overlay(&frame);
        self.frame = Some(frame.clone());
        let dirty = if self.full_redraw { None } else { dirty };
        self.layer.prepare_draw();
        let palette = self.render_palette();
        match surface.draw_update(frame, palette, overlay, self.font_pixels(), dirty) {
            Ok(presented) => self.full_redraw = !presented,
            Err(error) => {
                self.full_redraw = true;
                eprintln!("tether-desktop: draw: {error}");
            }
        }
    }

    /// The selection, as the renderer tints it (`TerminalSurface.renderOverlay`).
    fn overlay(&self, frame: &ScreenFrame) -> Option<OverlayDto> {
        let spans =
            self.selection.map(|chosen| selection::spans(chosen, frame)).unwrap_or_default();
        let selection = match (spans.first(), spans.last()) {
            (Some(first), Some(last)) => Some(SelectionDto {
                anchor_column: first.start as u32,
                anchor_row: first.row as u32,
                focus_column: (last.end - 1) as u32,
                focus_row: last.row as u32,
            }),
            _ => None,
        };
        // File candidates are dotted until an open action checks the path.
        let underlines: Vec<LinkUnderlineDto> = self
            .hovered
            .iter()
            .flat_map(|link| {
                let confirmed = tether_desktop::links::web_address(link).is_some();
                link.spans.iter().map(move |span| LinkUnderlineDto {
                    row: span.row.into(),
                    start: span.start.into(),
                    end: span.end.into(),
                    confirmed,
                })
            })
            .collect();
        if selection.is_none() && underlines.is_empty() {
            return None;
        }
        let accent = srgb(self.accent);
        Some(OverlayDto {
            selection,
            link_underlines: underlines,
            selection_color: RgbaDto { alpha: TEXT_SELECTION_OPACITY, ..accent },
            link_color: accent,
        })
    }

    pub fn close(&mut self) {
        if let Some(surface) = self.surface.take() {
            surface.close();
        }
        self.session.close();
    }

    fn font_pixels(&self) -> f32 {
        f32::from(self.appearance.font_points) * self.scale
    }

    /// Columns across what the side margins leave; rows down the whole
    /// height, so the last row meets the status bar.
    fn fit(&mut self) {
        let Some(metrics) = &self.metrics else { return };
        let margin = f32::from(self.appearance.padding) * self.scale * 2.0;
        let columns = fitted(self.pixels.0 as f32 - margin, metrics.cell_width, MAX_COLUMNS);
        let rows = fitted(self.pixels.1 as f32, metrics.line_height, MAX_ROWS);
        if (columns, rows) == self.grid {
            return;
        }
        self.grid = (columns, rows);
        if let Err(error) = self.session.resize(columns, rows) {
            eprintln!("tether-desktop: resize: {error}");
        }
    }
}

/// Whether `selection`'s rows show in `after` the text they showed in
/// `before`. Scrolled back, history growing under the viewport moves
/// neither; anything else that moves the viewport does.
fn selection_holds(before: &ScreenFrame, after: &ScreenFrame, selection: Selection) -> bool {
    let grown = i64::from(after.history_lines) - i64::from(before.history_lines);
    let moved = i64::from(after.viewport_offset) - i64::from(before.viewport_offset);
    let pinned = before.viewport_offset > 0 && moved == grown;
    before.columns == after.columns
        && before.alternate_screen == after.alternate_screen
        && (pinned || (grown == 0 && moved == 0))
        && (selection.start().row..=selection.end().row)
            .all(|row| before.lines.get(row).is_some_and(|line| after.lines.get(row) == Some(line)))
}

/// Patch the pane's cached frame from the session's damage feed.
fn apply_update(frame: &mut Option<ScreenFrame>, update: FrameUpdate) -> Option<Vec<u32>> {
    let (
        rows,
        cursor_row,
        cursor_column,
        cursor_shape,
        cursor_visible,
        title,
        viewport_offset,
        history_lines,
        mouse,
    ) = match update {
        FrameUpdate::Full { frame: full } => {
            *frame = Some(full);
            return None;
        }
        FrameUpdate::Rows {
            rows,
            cursor_row,
            cursor_column,
            cursor_shape,
            cursor_visible,
            title,
            viewport_offset,
            history_lines,
            mouse,
        } => (
            rows,
            cursor_row,
            cursor_column,
            cursor_shape,
            cursor_visible,
            title,
            viewport_offset,
            history_lines,
            mouse,
        ),
        FrameUpdate::Idle {
            cursor_row,
            cursor_column,
            cursor_shape,
            cursor_visible,
            title,
            viewport_offset,
            history_lines,
            mouse,
        } => (
            Vec::new(),
            cursor_row,
            cursor_column,
            cursor_shape,
            cursor_visible,
            title,
            viewport_offset,
            history_lines,
            mouse,
        ),
    };
    let line_count = frame.as_ref()?.lines.len();
    if rows.iter().any(|row| row.row as usize >= line_count) {
        *frame = None;
        return None;
    }
    let frame = frame.as_mut()?;
    let mut dirty = Vec::with_capacity(rows.len());
    for row in rows {
        frame.lines[row.row as usize] = row.line;
        dirty.push(row.row);
    }
    frame.cursor_row = cursor_row;
    frame.cursor_column = cursor_column;
    frame.cursor_shape = cursor_shape;
    frame.cursor_visible = cursor_visible;
    frame.title = title;
    frame.viewport_offset = viewport_offset;
    frame.history_lines = history_lines;
    frame.mouse = mouse;
    Some(dirty)
}

fn fitted(extent: f32, pitch: f32, cap: f32) -> u16 {
    if pitch <= 0.0 || !extent.is_finite() {
        return 1;
    }
    (extent / pitch).floor().clamp(1.0, cap) as u16
}

/// Reports a wheel to the program under the pointer. At most three presses;
/// positive `lines` goes back.
pub(crate) fn report_wheel(session: &Session, lines: i32, column: u16, row: u16) {
    let count = lines.unsigned_abs().min(3);
    if count == 0 {
        return;
    }
    let button = if lines > 0 { PointerButton::WheelUp } else { PointerButton::WheelDown };
    for _ in 0..count {
        let input = TerminalInput::Pointer {
            button,
            phase: PointerPhase::Press,
            column,
            row,
            modifiers: KeyModifiers::default(),
        };
        if let Err(error) = session.send(input) {
            eprintln!("tether-desktop: wheel: {error}");
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use tether_ffi::{CaretShape, MouseTracking, ScreenRow, UpdatedRow};

    use super::*;

    #[test]
    fn a_row_delta_preserves_the_other_lines_and_updates_the_caret() {
        let line = ScreenRow { runs: Vec::new() };
        let mut frame = None;
        let full = ScreenFrame {
            columns: 80,
            rows: 2,
            cursor_row: 0,
            cursor_column: 0,
            cursor_shape: CaretShape::Block,
            cursor_visible: true,
            alternate_screen: false,
            mouse: MouseTracking::Off,
            viewport_offset: 0,
            history_lines: 0,
            title: String::new(),
            lines: vec![line.clone(), line.clone()],
        };
        assert_eq!(apply_update(&mut frame, FrameUpdate::Full { frame: full }), None);
        let delta = FrameUpdate::Rows {
            rows: vec![UpdatedRow { row: 1, line: line.clone() }],
            cursor_row: 1,
            cursor_column: 12,
            cursor_shape: CaretShape::Block,
            cursor_visible: false,
            title: "editor".into(),
            viewport_offset: 3,
            history_lines: 20,
            mouse: MouseTracking::Drag,
        };
        assert_eq!(apply_update(&mut frame, delta), Some(vec![1]));
        let frame = frame.unwrap();
        assert_eq!(frame.lines[0], line);
        assert_eq!((frame.cursor_row, frame.cursor_column), (1, 12));
        assert!(!frame.cursor_visible);
        assert_eq!(frame.title, "editor");
        assert_eq!((frame.viewport_offset, frame.history_lines), (3, 20));
        assert_eq!(frame.mouse, MouseTracking::Drag);
    }

    fn screen(lines: &[&str], viewport_offset: u32, history_lines: u32) -> ScreenFrame {
        let line = |text: &&str| ScreenRow {
            runs: vec![tether_ffi::StyledRun {
                text: (*text).to_owned(),
                columns: text.chars().count() as u32,
                style: tether_ffi::CellStyle {
                    foreground: tether_ffi::CellColor::Named {
                        name: tether_ffi::ColorName::Foreground,
                    },
                    background: tether_ffi::CellColor::Named {
                        name: tether_ffi::ColorName::Background,
                    },
                    underline: tether_ffi::UnderlineStyle::None,
                    underline_color: None,
                    bold: false,
                    dim: false,
                    italic: false,
                    strikethrough: false,
                    inverse: false,
                    hidden: false,
                },
            }],
        };
        ScreenFrame {
            columns: 80,
            rows: lines.len() as u32,
            cursor_row: 0,
            cursor_column: 0,
            cursor_shape: CaretShape::Block,
            cursor_visible: true,
            alternate_screen: false,
            mouse: MouseTracking::Off,
            viewport_offset,
            history_lines,
            title: String::new(),
            lines: lines.iter().map(line).collect(),
        }
    }

    #[test]
    fn a_selection_does_not_outlive_the_text_under_it() {
        use selection::Point;
        let chosen = Selection { anchor: Point::new(1, 4), head: Point::new(1, 0) };
        let before = screen(&["one", "two", "three"], 0, 10);
        // Output elsewhere on the screen leaves it.
        assert!(selection_holds(&before, &screen(&["one", "two", "more"], 0, 10), chosen));
        // New output scrolled other text under it, or rewrote its row.
        assert!(!selection_holds(&before, &screen(&["two", "three", ""], 0, 11), chosen));
        assert!(!selection_holds(&before, &screen(&["one", "TWO", "three"], 0, 10), chosen));
        // The same rows after a scroll are other lines, even when they read the same.
        assert!(!selection_holds(&before, &screen(&["one", "two", "three"], 3, 10), chosen));
        assert!(!selection_holds(&before, &screen(&["one", "two", "three"], 0, 11), chosen));
        // Scrolled back, output arriving below pushes history and the viewport alike.
        let back = screen(&["one", "two", "three"], 5, 10);
        assert!(selection_holds(&back, &screen(&["one", "two", "three"], 7, 12), chosen));
        assert!(!selection_holds(&back, &screen(&["one", "two", "three"], 4, 10), chosen));
        // A row that is no longer on the screen.
        assert!(!selection_holds(&before, &screen(&["one"], 0, 10), chosen));
    }
}
