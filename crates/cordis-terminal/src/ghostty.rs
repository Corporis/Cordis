//! The visible text, cursor and Kitty images from one Ghostty render state.

mod find;
mod prompts;

use std::cell::{Ref, RefCell};
use std::collections::HashMap;
use std::io::Cursor as Reader;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use ghostty_vt::ffi;
use ghostty_vt::kitty::graphics::{Graphics, ImageFormat};
use ghostty_vt::render::{
    CellIterator, CursorVisualStyle, ImageIterator, ImagePlacement, RenderState, RowIterator,
    Snapshot,
};
use ghostty_vt::screen::{CellContentTag, CellWide, GridRef, Screen};
use ghostty_vt::style::{self, StyleColor};
use ghostty_vt::terminal::{Event, Mode, Options, Point, PointCoordinate, ScrollViewport};
use image::{ImageReader, Limits};

use crate::{
    Cell, Color, Cursor, CursorShape, HistoryRow, Keyboard, Modes, MouseEncoding, MouseMotion,
    NamedColor, Palette, Position, ScreenSize, Style, Underline, Viewport,
};

/// What the images of one screen may take decoded: room for a 32-megapixel
/// photo. The far side is untrusted, so there is an end to it.
const MAX_IMAGE_BYTES: u64 = 128 * 1024 * 1024;

/// The pixels of a cell nobody has measured: an image placed before then
/// still needs a shape.
const ASSUMED_CELL: [u32; 2] = [8, 16];

/// An immutable RGBA8 raster, shared by all placements of the same upload.
#[derive(Debug, PartialEq, Eq)]
pub struct ImagePixels {
    pub size: [u32; 2],
    pub rgba: Arc<[u8]>,
}

/// A visible image. The source rectangle is in raster pixels and the
/// destination is relative to the terminal grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalImage {
    pub pixels: Arc<ImagePixels>,
    pub cell: [i32; 2],
    pub cell_offset: [u32; 2],
    pub size: [u32; 2],
    pub source: [u32; 4],
    pub z: i32,
}

pub(crate) struct Display {
    render: RenderState,
    row_iterator: RowIterator,
    cell_iterator: CellIterator,
    rows: Vec<Arc<[Cell]>>,
    cursor: Cursor,
    dirty: bool,
    rebuild: bool,
    graphics: ImageState,
    /// A finished frame was captured as a render hold began, and nobody has
    /// been told (`Ghostty::take_captured`).
    captured: bool,
}

struct ImageState {
    placements: ImageIterator,
    images: Arc<[TerminalImage]>,
    pixels: HashMap<(u32, u64), Arc<ImagePixels>>,
    generation: Option<(Screen, u64)>,
}

pub(crate) struct Ghostty {
    terminal: ghostty_vt::Terminal,
    /// Shared with the render hold callback, which the terminal owns.
    display: Rc<RefCell<Display>>,
    /// `None` until a frontend has said how big it draws one.
    cell_size: Option<[u32; 2]>,
    /// The search a person is running, while they are.
    search: Option<ghostty_vt::search::Search>,
    /// The prompt last moved to (`jump_to_prompt`).
    jumped: Option<prompts::Jumped>,
}

// The C API requires serial access to a terminal and allows access from the
// IO and render threads under a lock (render.h). These handles stay together
// and are never shared independently: the one callback set is owned by the
// terminal, and its handle on the display never leaves this value.
unsafe impl Send for Ghostty {}

impl Ghostty {
    pub(crate) fn new(
        size: ScreenSize,
        scrollback_lines: usize,
    ) -> Result<Self, ghostty_vt::Error> {
        static DECODER: OnceLock<bool> = OnceLock::new();
        // The system interface is process-global. Configure it before any
        // terminal is created. The decoder itself has no shared state.
        let installed = DECODER.get_or_init(|| unsafe {
            ffi::ghostty_sys_set(ffi::SysOption::DECODE_PNG, decode_png as *const _)
                == ffi::Result::SUCCESS
        });
        if !installed {
            return Err(ghostty_vt::Error::InvalidValue);
        }
        let mut terminal = ghostty_vt::Terminal::new(Options {
            cols: size.columns,
            rows: size.rows,
            ..Options::default()
        })?;
        // Preserve the existing cell widths for recorded output and terminal
        // programs. Applications can still opt into Unicode grapheme mode.
        terminal.set_mode_default(Mode::GRAPHEME_CLUSTER, false)?;
        terminal.set_scrollback_max_bytes((scrollback_lines == 0).then_some(0))?;
        terminal.set_scrollback_max_lines(Some(scrollback_lines.max(1)))?;
        terminal.set_kitty_image_storage_limit(MAX_IMAGE_BYTES)?;
        terminal.set_clipboard_write_max_bytes(Some(1024 * 1024))?;
        // Programs ask XTVERSION who draws their images, through tmux too, and
        // know this engine as Ghostty; its own answer, `libghostty`, they do not.
        terminal
            .set_xtversion(Some(format!("ghostty {}", ghostty_vt::build_info::pinned_version())));
        // File and shared-memory image transfers default to disabled. The
        // same terminal can receive bytes from an untrusted remote shell.
        let mut engine = Self {
            terminal,
            display: Rc::new(RefCell::new(Display {
                render: RenderState::new()?,
                row_iterator: RowIterator::new()?,
                cell_iterator: CellIterator::new()?,
                rows: Vec::new(),
                cursor: Cursor {
                    position: Position::new(0, 0),
                    shape: CursorShape::Hidden,
                    visible: false,
                },
                dirty: true,
                rebuild: false,
                graphics: ImageState {
                    placements: ImageIterator::new()?,
                    images: Arc::default(),
                    pixels: HashMap::new(),
                    generation: None,
                },
                captured: false,
            })),
            cell_size: None,
            search: None,
            jumped: None,
        };
        let display = Rc::clone(&engine.display);
        engine.terminal.set_render_hold(Some(Box::new(move |terminal, held| {
            let mut display = display.borrow_mut();
            display.dirty = true;
            if held {
                // What the program wants left on screen while it redraws.
                display.capture(terminal);
                display.captured = true;
            }
        })));
        engine.resize(size, None);
        Ok(engine)
    }

    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        self.terminal.vt_write(bytes);
        let mut display = self.display.borrow_mut();
        display.dirty = true;
        // Ghostty 1.0.1 can skip marking a row dirty when a zero-width
        // codepoint modifies a cell in legacy width mode. The raw grid is
        // correct. Refresh its render snapshot, including for split UTF-8.
        display.rebuild |= !bytes.is_ascii()
            && std::str::from_utf8(bytes).map_or(true, |text| {
                text.chars().any(|c| !c.is_ascii() && ghostty_vt::unicode::codepoint_width(c) == 0)
            });
    }

    pub(crate) fn finish_sequence(&mut self, byte: u8) -> bool {
        self.display.borrow_mut().dirty = true;
        match self.terminal.vt_write_until_ground(&[byte]) {
            Ok(Some(0)) | Err(_) => {
                self.terminal.vt_write(&[byte]);
                false
            }
            Ok(Some(1)) => true,
            _ => false,
        }
    }

    pub(crate) fn events(&mut self) -> impl Iterator<Item = Event> + '_ {
        self.terminal.events()
    }

    pub(crate) fn set_palette(&mut self, palette: Option<Palette>) {
        fn rgb(value: crate::Rgb) -> style::RgbColor {
            style::RgbColor { r: value.red, g: value.green, b: value.blue }
        }
        let _ = self.terminal.set_default_fg_color(palette.map(|p| rgb(p.foreground)));
        let _ = self.terminal.set_default_bg_color(palette.map(|p| rgb(p.background)));
        let _ = self.terminal.set_default_cursor_color(palette.map(|p| rgb(p.cursor)));
        let colors = palette.and_then(|p| {
            let mut colors = self.terminal.default_color_palette().ok()?;
            for (index, color) in p.ansi.into_iter().enumerate() {
                colors.set(style::PaletteIndex(index as u8), rgb(color));
            }
            Some(colors)
        });
        let _ = self.terminal.set_default_color_palette(colors);
    }

    pub(crate) fn resize(&mut self, size: ScreenSize, cell: Option<[u32; 2]>) -> bool {
        let [width, height] = cell.unwrap_or(ASSUMED_CELL);
        if self.terminal.resize(size.columns, size.rows, width, height).is_ok() {
            self.cell_size = cell;
            self.terminal.set_size_reports(cell.is_some());
            self.display.borrow_mut().graphics.generation = None;
            self.display.borrow_mut().dirty = true;
            true
        } else {
            false
        }
    }

    pub(crate) fn cell_size(&self) -> Option<[u32; 2]> {
        self.cell_size
    }

    pub(crate) fn set_scrollback_limit(&mut self, lines: Option<usize>) {
        let _ = self.terminal.set_scrollback_max_bytes((lines == Some(0)).then_some(0));
        let _ = self.terminal.set_scrollback_max_lines(lines.map(|n| n.max(1)));
        self.display.borrow_mut().dirty = true;
    }

    pub(crate) fn history_depth(&self) -> usize {
        self.terminal.scrollback_rows().unwrap_or_default()
    }

    pub(crate) fn viewport(&self, limit: usize) -> Viewport {
        let depth = self.history_depth();
        let offset = if self.terminal.is_viewport_active() == Ok(true) {
            0
        } else {
            self.terminal.scrollbar().map_or(0, |bar| depth.saturating_sub(bar.offset as usize))
        };
        Viewport { offset: offset.min(limit), history: depth.min(limit) }
    }

    pub(crate) fn set_viewport(&mut self, offset: usize) {
        if offset == 0 && self.terminal.is_viewport_active() == Ok(true) {
            return;
        }
        let row = self.history_depth().saturating_sub(offset);
        let scroll = if offset == 0 { ScrollViewport::Bottom } else { ScrollViewport::Row(row) };
        self.terminal.scroll_viewport(scroll);
        self.display.borrow_mut().dirty = true;
    }

    pub(crate) fn cap_viewport(&mut self, limit: usize) {
        let offset = self.viewport(usize::MAX).offset;
        if offset > limit {
            self.set_viewport(limit);
        }
    }

    /// Rows of the scrollback and the screen under it, counted from the
    /// oldest, for the archive.
    pub(crate) fn history_rows(
        &mut self,
        columns: u16,
        rows: std::ops::Range<usize>,
    ) -> Vec<HistoryRow> {
        let depth = self.history_depth();
        let mut out = self.scrollback_rows(columns, rows.start..rows.end.min(depth));
        let active = rows.start.max(depth)..rows.end.max(depth);
        out.extend(self.active_rows(columns, active.start - depth..active.end - depth));
        out
    }

    /// Rows of the screen itself, whatever the viewport shows.
    /// Where the cursor is now, read from the engine rather than the last
    /// frame drawn.
    pub(crate) fn live_cursor(&self) -> Option<Position> {
        let column = self.terminal.cursor_x().ok()?;
        let row = self.terminal.cursor_y().ok()?;
        Some(Position::new(row, column))
    }

    pub(crate) fn active_rows(
        &self,
        columns: u16,
        rows: std::ops::Range<usize>,
    ) -> Vec<HistoryRow> {
        rows.filter_map(|row| self.archive_row(columns, Point::Active, row)).collect()
    }

    /// Ghostty finds a cell of the viewport at once, but walks the scrollback
    /// from its top for any other. The viewport is moved over the rows to
    /// read and put back; nothing is drawn between.
    fn scrollback_rows(&mut self, columns: u16, rows: std::ops::Range<usize>) -> Vec<HistoryRow> {
        let height = usize::from(self.terminal.rows().unwrap_or_default());
        if rows.is_empty() || height == 0 {
            return Vec::new();
        }
        let shown = self.shown_viewport();
        let mut out = Vec::with_capacity(rows.len());
        let mut top = rows.start;
        while top < rows.end {
            self.terminal.scroll_viewport(ScrollViewport::Row(top));
            let count = height.min(rows.end - top);
            out.extend(
                (0..count).filter_map(|row| self.archive_row(columns, Point::Viewport, row)),
            );
            top += count;
        }
        self.terminal.scroll_viewport(shown);
        out
    }

    /// Where the viewport is, to be put back after paging it over rows.
    fn shown_viewport(&self) -> ScrollViewport {
        if self.terminal.is_viewport_active() == Ok(true) {
            return ScrollViewport::Bottom;
        }
        self.terminal
            .scrollbar()
            .map_or(ScrollViewport::Bottom, |bar| ScrollViewport::Row(bar.offset as usize))
    }

    fn archive_row(&self, columns: u16, space: Space, row: usize) -> Option<HistoryRow> {
        let wrapped = self.grid_ref_in(space, row, 0)?.row().ok()?.is_wrapped().ok()?;
        let mut cells: Vec<Cell> = Vec::with_capacity(usize::from(columns));
        for column in 0..columns {
            let cell = self.grid_cell_in(space, row, column)?;
            if cell.wide == CellWide::SpacerTail && cells.last().is_some_and(|last| last.width == 2)
            {
                continue;
            }
            cells.push(cell.cell);
        }
        Some(HistoryRow { columns, wrapped, cells })
    }

    fn grid_ref_in(&self, space: Space, row: usize, column: u16) -> Option<GridRef<'_>> {
        let point = PointCoordinate { x: column, y: row.try_into().ok()? };
        self.terminal.grid_ref(space(point)).ok()
    }

    pub(crate) fn grid_ref(&self, row: usize, column: u16) -> Option<GridRef<'_>> {
        self.grid_ref_in(Point::Screen, row, column)
    }

    pub(crate) fn grid_cell(&self, row: usize, column: u16) -> Option<GridCell> {
        self.grid_cell_in(Point::Screen, row, column)
    }

    fn grid_cell_in(&self, space: Space, row: usize, column: u16) -> Option<GridCell> {
        let grid = self.grid_ref_in(space, row, column)?;
        let raw = grid.cell().ok()?;
        let wide = raw.wide().ok()?;
        // Most of an archived row is blank, and the style and text of a blank
        // cell cost more than asking whether it has any.
        if wide == CellWide::Narrow
            && raw.has_text() == Ok(false)
            && raw.has_styling() == Ok(false)
            && raw.content_tag() == Ok(CellContentTag::Codepoint)
        {
            let hyperlink = raw.has_hyperlink().unwrap_or_default();
            return Some(GridCell { cell: Cell::blank(), wide, hyperlink });
        }
        let width = if wide == CellWide::Wide
            && column
                .checked_add(1)
                .and_then(|x| self.grid_ref_in(space, row, x))
                .and_then(|next| next.cell().ok())
                .is_some_and(|next| next.wide() == Ok(CellWide::SpacerTail))
        {
            2
        } else {
            1
        };
        let mut inline = ['\0'; 8];
        let mut text: String = match grid.graphemes(&mut inline) {
            Ok(len) => inline[..len].iter().collect(),
            Err(ghostty_vt::Error::OutOfSpace { required }) => {
                let mut chars = vec!['\0'; required];
                let len = grid.graphemes(&mut chars).ok()?;
                chars[..len].iter().collect()
            }
            Err(_) => return None,
        };
        normalize_text(&mut text);
        let style = display_style(grid.style().ok()?, raw).ok()?;
        Some(GridCell {
            cell: Cell { text, width, style },
            wide,
            hyperlink: raw.has_hyperlink().unwrap_or_default(),
        })
    }

    pub(crate) fn hyperlink_uri(&self, row: usize, column: u16) -> Option<String> {
        let grid = self.grid_ref(row, column)?;
        let mut inline = [0; 256];
        let bytes = match grid.hyperlink_uri(&mut inline) {
            Ok(0) => return None,
            Ok(len) => return std::str::from_utf8(&inline[..len]).ok().map(str::to_owned),
            Err(ghostty_vt::Error::OutOfSpace { required }) => {
                let mut bytes = vec![0; required];
                let len = grid.hyperlink_uri(&mut bytes).ok()?;
                bytes.truncate(len);
                bytes
            }
            Err(_) => return None,
        };
        String::from_utf8(bytes).ok()
    }

    pub(crate) fn format_link_cells(
        &self,
        start: (usize, u16),
        end: (usize, u16),
    ) -> Option<ghostty_vt::alloc::Bytes> {
        use ghostty_vt::{
            fmt::{Format, Formatter, FormatterOptions},
            selection::Selection,
        };
        let selection =
            Selection::new(self.grid_ref(start.0, start.1)?, self.grid_ref(end.0, end.1)?, false);
        let options = FormatterOptions::new().with_format(Format::Vt).with_selection(&selection);
        Formatter::new(&self.terminal, options).ok()?.format_alloc().ok()
    }

    /// The active screen with everything a program set that changes what
    /// later bytes do — modes, cursor, style, scrolling region, tab stops,
    /// keyboard protocols — as VT a fresh terminal of the same size
    /// replays.
    pub(crate) fn format_state(&self) -> Option<ghostty_vt::alloc::Bytes> {
        use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
        let options = FormatterOptions::new()
            .with_format(Format::Vt)
            .with_palette(true)
            .with_modes(true)
            .with_scrolling_region(true)
            .with_tabstops(true)
            .with_pwd(true)
            .with_keyboard(true)
            .with_cursor(true)
            .with_style(true)
            .with_hyperlink(true)
            .with_protection(true)
            .with_kitty_keyboard(true)
            .with_charsets(true);
        Formatter::new(&self.terminal, options).ok()?.format_alloc().ok()
    }

    /// The screen to draw: the live grid, or while a program holds it
    /// (synchronized output) the frame it held.
    pub(crate) fn snapshot(&self) -> Ref<'_, Display> {
        if self.display.borrow().dirty && !self.holding() {
            self.display.borrow_mut().capture(&self.terminal);
        }
        self.display.borrow()
    }

    /// Whether a program is part way through a redraw (DECSET 2026). Asked of
    /// the mode, which a resize or reset clears without an event.
    pub(crate) fn holding(&self) -> bool {
        self.terminal.mode(Mode::SYNC_OUTPUT).unwrap_or_default()
    }

    /// Shows the live grid whatever the program is part way through.
    pub(crate) fn end_hold(&mut self) {
        let _ = self.terminal.set_mode(Mode::SYNC_OUTPUT, false);
        self.display.borrow_mut().dirty = true;
    }

    /// Whether a hold began, and captured a frame, since last asked.
    pub(crate) fn take_captured(&mut self) -> bool {
        std::mem::take(&mut self.display.borrow_mut().captured)
    }

    pub(crate) fn is_alternate_screen(&self) -> bool {
        self.terminal.active_screen() == Ok(Screen::Alternate)
    }

    pub(crate) fn modes(&self) -> Modes {
        let set = |mode| self.terminal.mode(mode).unwrap_or_default();
        Modes {
            alternate_screen: self.is_alternate_screen(),
            bracketed_paste: set(Mode::BRACKETED_PASTE),
            application_cursor_keys: set(Mode::DECCKM),
            mouse_reporting: self.terminal.is_mouse_tracking().unwrap_or_default(),
            mouse_motion: if set(Mode::ANY_MOUSE) {
                MouseMotion::Any
            } else if set(Mode::BUTTON_MOUSE) {
                MouseMotion::Drag
            } else {
                MouseMotion::None
            },
            mouse_encoding: if set(Mode::SGR_MOUSE) {
                MouseEncoding::Sgr
            } else if set(Mode::UTF8_MOUSE) {
                MouseEncoding::Utf8
            } else {
                MouseEncoding::Normal
            },
            line_wrap: set(Mode::WRAPAROUND),
            keyboard: self.keyboard(),
        }
    }

    fn keyboard(&self) -> Keyboard {
        let set = |mode| self.terminal.mode(mode).unwrap_or_default();
        Keyboard {
            keypad_application: set(Mode::KEYPAD_KEYS),
            ignore_keypad_with_numlock: set(Mode::NUMLOCK_KEYPAD),
            alt_esc_prefix: set(Mode::ALT_ESC_PREFIX),
            backarrow: set(Mode::BACKARROW_KEY_MODE),
            modify_other_keys: modify_other_keys(&self.terminal),
            kitty: self.terminal.kitty_keyboard_flags().map_or(0, |flags| flags.bits()),
        }
    }
}

/// Whether the far side set xterm's modifyOtherKeys 2. The engine keeps
/// that to itself — it configures an encoder from it and has no getter —
/// so an encoder set from the terminal, Kitty off, is asked what
/// Shift+Space sends: `CSI 27;2;32~` under the mode, a space otherwise.
fn modify_other_keys(terminal: &ghostty_vt::Terminal) -> bool {
    use ghostty_vt::key::{Encoder, Event, Key, KittyKeyFlags, Mods};
    let (Ok(mut encoder), Ok(mut space)) = (Encoder::new(), Event::new()) else {
        return false;
    };
    encoder.set_options_from_terminal(terminal).set_kitty_flags(KittyKeyFlags::DISABLED);
    space.set_key(Key::Space).set_mods(Mods::SHIFT).set_utf8(Some(" "));
    let mut sent = Vec::new();
    encoder.encode_to_vec(&space, &mut sent).is_ok() && sent.first() == Some(&0x1b)
}

impl Display {
    pub(crate) fn rows(&self) -> &[Arc<[Cell]>] {
        &self.rows
    }

    pub(crate) fn cursor(&self) -> Cursor {
        self.cursor
    }

    pub(crate) fn images(&self) -> Arc<[TerminalImage]> {
        Arc::clone(&self.graphics.images)
    }

    fn capture(&mut self, terminal: &ghostty_vt::Terminal) {
        if let Err(error) = self.refresh(terminal) {
            tracing::debug!(%error, "could not read terminal display");
        }
    }

    fn refresh(&mut self, terminal: &ghostty_vt::Terminal) -> Result<(), ghostty_vt::Error> {
        if self.rebuild {
            self.render = RenderState::new()?;
            self.graphics.generation = None;
            self.rebuild = false;
        }
        let snapshot = self.render.update(terminal)?;
        let cursor = snapshot.cursor()?;
        let live_row = terminal.cursor_y()?;
        let live_column = terminal.cursor_x()?;
        let rows = snapshot.rows()?;
        let view = cursor.viewport;
        let visible = cursor.visible && view.is_some();
        self.cursor = Cursor {
            position: Position::new(
                view.map_or(live_row, |point| point.y).min(rows.saturating_sub(1)),
                view.map_or(live_column, |point| point.x),
            ),
            shape: if !visible {
                CursorShape::Hidden
            } else {
                match cursor.visual_style {
                    CursorVisualStyle::Bar => CursorShape::Beam,
                    CursorVisualStyle::Underline => CursorShape::Underline,
                    _ => CursorShape::Block,
                }
            },
            visible,
        };

        self.rows.resize_with(usize::from(rows), Arc::default);
        let mut iterator = self.row_iterator.update(&snapshot)?;
        while let Some((index, row)) = iterator.next_dirty() {
            let mut cells = self.cell_iterator.update(row)?;
            let mut line: Vec<Cell> = Vec::with_capacity(usize::from(snapshot.cols()?));
            let mut wide = false;
            while let Some(cell) = cells.next() {
                let raw = cell.raw_cell()?;
                let width = raw.wide()?;
                if width == CellWide::SpacerTail && wide {
                    if let Some(last) = line.last_mut() {
                        last.width = 2;
                    }
                    wide = false;
                    continue;
                }
                wide = width == CellWide::Wide;
                let style = display_style(cell.style()?, raw)?;
                let mut text = String::new();
                cell.graphemes_utf8(&mut text)?;
                normalize_text(&mut text);
                line.push(Cell { text, width: 1, style });
            }
            if let Some(kept) = self.rows.get_mut(usize::from(index))
                && kept.as_ref() != line
            {
                *kept = line.into();
            }
        }

        if let Err(error) = self.graphics.refresh(terminal, &snapshot) {
            tracing::debug!(%error, "could not read terminal graphics");
            self.graphics.images = Arc::default();
            self.graphics.generation = None;
        }
        snapshot.clean()?;
        self.dirty = false;
        Ok(())
    }
}

impl ImageState {
    fn refresh(
        &mut self,
        terminal: &ghostty_vt::Terminal,
        snapshot: &Snapshot<'_>,
    ) -> Result<(), ghostty_vt::Error> {
        let screen = terminal.active_screen()?;
        let generation = snapshot.image_placements_generation()?;
        if self.generation == Some((screen, generation)) {
            return Ok(());
        }
        let mut previous = if self.generation.is_some_and(|(previous, _)| previous == screen) {
            std::mem::take(&mut self.pixels)
        } else {
            HashMap::new()
        };
        self.pixels.clear();
        let graphics = terminal.kitty_graphics()?;
        let mut placements = self.placements.update(snapshot)?;
        let mut images = Vec::new();
        while let Some(placement) = placements.next() {
            let placement = placement?;
            let key = (placement.image_id, placement.image_generation);
            let pixels = if let Some(pixels) = self.pixels.get(&key) {
                Arc::clone(pixels)
            } else if let Some(pixels) = previous.remove(&key) {
                pixels
            } else {
                let Some(pixels) = raster(&graphics, &placement) else { continue };
                Arc::new(pixels)
            };
            self.pixels.insert(key, Arc::clone(&pixels));
            images.push(TerminalImage {
                pixels,
                cell: [placement.viewport_col, placement.viewport_row],
                cell_offset: [placement.cell_offset_x, placement.cell_offset_y],
                size: [placement.pixel_width, placement.pixel_height],
                source: [
                    placement.source_x,
                    placement.source_y,
                    placement.source_width,
                    placement.source_height,
                ],
                z: placement.z,
            });
        }
        images.sort_by_key(|image| image.z);
        self.images = images.into();
        self.generation = Some((screen, generation));
        Ok(())
    }
}

/// What a cell's coordinates count from.
type Space = fn(PointCoordinate) -> Point;

pub(crate) struct GridCell {
    pub cell: Cell,
    pub wide: CellWide,
    pub hyperlink: bool,
}

fn normalize_text(text: &mut String) {
    if text.is_empty() || text == "\t" || text.starts_with('\u{10eeee}') {
        text.clear();
        text.push(' ');
    }
}

fn display_style(
    style: style::Style,
    raw: ghostty_vt::screen::Cell,
) -> Result<Style, ghostty_vt::Error> {
    let background = match raw.content_tag()? {
        CellContentTag::BgColorPalette => StyleColor::Palette(raw.bg_color_palette()?),
        CellContentTag::BgColorRgb => StyleColor::Rgb(raw.bg_color_rgb()?),
        _ => style.bg_color,
    };
    Ok(Style {
        foreground: color(style.fg_color).unwrap_or(Color::Named(NamedColor::Foreground)),
        background: color(background).unwrap_or(Color::Named(NamedColor::Background)),
        underline: match style.underline {
            style::Underline::Single => Underline::Single,
            style::Underline::Double => Underline::Double,
            style::Underline::Curly => Underline::Curly,
            style::Underline::Dotted => Underline::Dotted,
            style::Underline::Dashed => Underline::Dashed,
            _ => Underline::None,
        },
        underline_color: color(style.underline_color),
        bold: style.bold,
        dim: style.faint,
        italic: style.italic,
        strikethrough: style.strikethrough,
        inverse: style.inverse,
        hidden: style.invisible,
    })
}

fn color(color: StyleColor) -> Option<Color> {
    const ANSI: [NamedColor; 16] = [
        NamedColor::Black,
        NamedColor::Red,
        NamedColor::Green,
        NamedColor::Yellow,
        NamedColor::Blue,
        NamedColor::Magenta,
        NamedColor::Cyan,
        NamedColor::White,
        NamedColor::BrightBlack,
        NamedColor::BrightRed,
        NamedColor::BrightGreen,
        NamedColor::BrightYellow,
        NamedColor::BrightBlue,
        NamedColor::BrightMagenta,
        NamedColor::BrightCyan,
        NamedColor::BrightWhite,
    ];
    match color {
        StyleColor::None => None,
        StyleColor::Rgb(value) => Some(Color::Rgb { red: value.r, green: value.g, blue: value.b }),
        StyleColor::Palette(index) => Some(
            ANSI.get(usize::from(index.0)).copied().map_or(Color::Indexed(index.0), Color::Named),
        ),
    }
}

fn raster(graphics: &Graphics<'_>, placement: &ImagePlacement) -> Option<ImagePixels> {
    let image = graphics.image(placement.image_id)?;
    let size = [image.width().ok()?, image.height().ok()?];
    let count = usize::try_from(u64::from(size[0]) * u64::from(size[1])).ok()?;
    if count == 0 || count > MAX_IMAGE_BYTES as usize / 4 {
        return None;
    }
    let data = image.data().ok()?;
    let rgba: Arc<[u8]> = match image.format().ok()? {
        ImageFormat::Rgba if data.len() == count * 4 => data.into(),
        ImageFormat::Rgb if data.len() == count * 3 => {
            data.as_chunks::<3>().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]).collect()
        }
        ImageFormat::GrayAlpha if data.len() == count * 2 => {
            data.as_chunks::<2>().0.iter().flat_map(|&[gray, a]| [gray, gray, gray, a]).collect()
        }
        ImageFormat::Gray if data.len() == count => {
            data.iter().flat_map(|&gray| [gray, gray, gray, 255]).collect()
        }
        _ => return None,
    };
    Some(ImagePixels { size, rgba })
}

unsafe extern "C" fn decode_png(
    _: *mut std::ffi::c_void,
    allocator: *const ffi::Allocator,
    data: *const u8,
    len: usize,
    out: *mut ffi::SysImage,
) -> bool {
    if data.is_null() || len == 0 || len as u64 > MAX_IMAGE_BYTES {
        return false;
    }
    // Ghostty owns the input for this call and zero-initializes the output.
    let data = unsafe { std::slice::from_raw_parts(data, len) };
    let mut reader = ImageReader::with_format(Reader::new(data), image::ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(MAX_IMAGE_BYTES);
    reader.limits(limits);
    let Ok(image) = reader.decode() else { return false };
    if u64::from(image.width()) * u64::from(image.height()) * 4 > MAX_IMAGE_BYTES {
        return false;
    }
    let rgba = image.into_rgba8();
    let len = rgba.as_raw().len();
    // The C API transfers ownership of this allocation to the terminal.
    let pixels = unsafe { ffi::ghostty_alloc(allocator, len) };
    if pixels.is_null() {
        return false;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(rgba.as_raw().as_ptr(), pixels, len);
        out.write(ffi::SysImage {
            width: rgba.width(),
            height: rgba.height(),
            data: pixels,
            data_len: len,
        });
    }
    true
}
