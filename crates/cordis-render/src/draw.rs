//! What to paint, in the shape any backend can consume.
//!
//! Plain data. No `wgpu`, no `glyphon`, no `cosmic-text`, no UI toolkit type
//! (spec §8, §14): a headless test must be able to exercise a frame with no
//! GPU and no window linked. The GPU renderer turns this into a pass; a
//! software renderer could turn it into pixels; a test asserts against it
//! directly.

/// A straight colour, alpha included.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub alpha: f32,
}

impl Rgba {
    pub const fn new(red: f32, green: f32, blue: f32, alpha: f32) -> Self {
        Self { red, green, blue, alpha }
    }

    /// As four bytes, the form a GPU vertex wants.
    pub fn to_bytes(self) -> [u8; 4] {
        fn byte(value: f32) -> u8 {
            (value.clamp(0.0, 1.0) * 255.0).round() as u8
        }
        [byte(self.red), byte(self.green), byte(self.blue), byte(self.alpha)]
    }

    pub fn with_alpha(self, alpha: f32) -> Self {
        Self { alpha, ..self }
    }
}

/// A filled rectangle — a cell background, a selection, a cursor body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BgRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub color: Rgba,
}

/// One attributed string placed on the grid.
///
/// `width` is the box the run covers (`columns × cell_width`, cut at the
/// last visible column), not the string's own advance. The backend places
/// each cell's glyphs at that cell — that is what keeps the eightieth column
/// where the cursor is. Underlines and strikes are not here: the layout
/// draws them on the grid ([`DrawList::figures`]).
#[derive(Debug, Clone, PartialEq)]
pub struct TextRun {
    pub font_size: f32,
    pub cell_width: f32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub text: String,
    /// How many columns all of `text` covers, the clipped ones included.
    pub columns: u32,
    /// Where each cell's text begins in `text`, in bytes; empty when every
    /// cell is one character ([`crate::Run::boundaries`]).
    pub boundaries: Vec<u32>,
    /// From the top of the row to the baseline every fragment of it shares.
    pub baseline: f32,
    pub color: Rgba,
    pub bold: bool,
    pub italic: bool,
}

/// The caret, as a box. A block is painted opaque under the glyphs, and the
/// character in it is drawn again in a colour that reads on it, as Ghostty
/// and kitty draw theirs; a beam or an underline is painted over them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CursorQuad {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub color: Rgba,
    pub shape: crate::frame::Caret,
}

/// A clipped image. Bounds are physical pixels and UVs are texture fractions,
/// both ordered left, top, right, bottom.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageQuad {
    pub rgba: std::sync::Arc<[u8]>,
    pub pixel_size: [u32; 2],
    pub bounds: [f32; 4],
    pub uv: [f32; 4],
    pub z: i32,
}

/// A cell on the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub column: u32,
    pub row: u32,
}

/// A run of columns on one row. `end` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellSpan {
    pub row: u32,
    pub start: u32,
    pub end: u32,
}

/// The pointer's own marks: a selection, and the underlines under links.
///
/// The frontend contract already carries selection (spec §14). Links are
/// Decision/0015: the terminal finds the shape, the frontend underlines what
/// a person is pointing at and says what opening does.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Overlay {
    /// A drag selection, as the two cells the drag started and ended on.
    pub selection: Option<(Cell, Cell)>,
    /// Underlines under a hovered link: one span per row it is drawn on
    /// (Decision/0015: a wrapped link is one link, and covers every row).
    pub link_underlines: Vec<CellSpan>,
    /// What to fill a selected cell with. The consumer owns this the way it
    /// owns the palette (Decision 0011); the caller's selection tint.
    pub selection_color: Rgba,
    /// What to underline a link with.
    pub link_color: Rgba,
    /// Matches of a search on the rows in view, filled under the glyphs.
    pub found: Vec<CellSpan>,
    /// The match a person is on, filled over the others.
    pub chosen: Vec<CellSpan>,
    /// What to fill a match with, and the one a person is on.
    pub found_color: Rgba,
    pub chosen_color: Rgba,
    /// The selection's two ends marked for a finger, in this colour: a bar
    /// at each end, a knob above the first cell and below the last — what a
    /// touch screen drags to change it. `None` draws none.
    pub handles: Option<Rgba>,
}

/// Where the selection's handles are drawn, in pixels from the grid's top
/// left: the knob above `first` and the knob below `last`, each as its
/// centre. What a touch view hit-tests against, so the two cannot drift.
pub fn handle_knobs(metrics: &crate::FontMetrics, first: Cell, last: Cell) -> [(f32, f32); 2] {
    let knob = knob_size(metrics);
    [
        (metrics.cell_x(first.column), metrics.cell_y(first.row) - knob / 2.0),
        (
            metrics.cell_x(last.column + 1),
            metrics.cell_y(last.row) + metrics.line_height + knob / 2.0,
        ),
    ]
}

/// A knob's side: big enough to see under a fingertip, in proportion to
/// the text.
pub(crate) fn knob_size(metrics: &crate::FontMetrics) -> f32 {
    (metrics.line_height * 0.45).round().max(6.0)
}

/// Everything one frame needs painted, in paint order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DrawList {
    /// The page. Everything else draws over it.
    pub background: Rgba,
    /// Cell backgrounds that differ from the page — runs with their own
    /// colour, inverse video, selections.
    pub rects: Vec<BgRect>,
    /// Glyphs, top-to-bottom, left-to-right within a row.
    pub texts: Vec<TextRun>,
    /// Box drawing, blocks, Powerline separators, underlines and strikes,
    /// drawn on the grid rather than from a font, in the glyphs' layer.
    pub figures: Vec<BgRect>,
    pub images: Vec<ImageQuad>,
    /// At most one caret: a block under the glyphs, the others over them.
    pub cursor: Option<CursorQuad>,
    /// How much of the page lies over everything else: a screen faded as
    /// the last of a session that went away. 0 shows it as it is.
    pub veil: f32,
}

impl DrawList {
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
            && self.texts.is_empty()
            && self.figures.is_empty()
            && self.images.is_empty()
            && self.cursor.is_none()
    }
}

impl Default for Rgba {
    fn default() -> Self {
        Self::new(0.0, 0.0, 0.0, 1.0)
    }
}
