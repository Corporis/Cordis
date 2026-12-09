//! The screen, in the shape a renderer draws.
//!
//! Not a cell grid and not `libghostty-vt`'s types (spec §8). Rows are
//! long stretches of identical style and identical width, so a run is one
//! attributed string — which is also what a text renderer wants (spec §14).
//!
//! These types mirror the frontend contract (`cordis-core`'s `ScreenFrame`)
//! without depending on it: `cordis-core` reaches `cordis-ssh`, and this
//! crate must not (spec §3). The conversion is a field map in `cordis-view`,
//! not a rename of a dependency.

/// One of the palette entries a terminal names rather than resolves.
///
/// Still named here: the *consumer* owns the palette (Decision 0011), and a
/// light theme must be free to draw "red" as its own red.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Name {
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    White,
    BrightBlack,
    BrightRed,
    BrightGreen,
    BrightYellow,
    BrightBlue,
    BrightMagenta,
    BrightCyan,
    BrightWhite,
    /// The theme's default text colour.
    Foreground,
    /// The theme's default background colour.
    Background,
    /// The colour the cursor is drawn in.
    Cursor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    Named(Name),
    /// An index into the 256-colour palette.
    Indexed(u8),
    Rgb {
        red: u8,
        green: u8,
        blue: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Underline {
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

/// What the caret looks like. `Hidden` is a shape as well as a flag: a
/// full-screen program hides the cursor constantly while redrawing, and
/// drawing it anyway is how a terminal ends up with a block flickering
/// across the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caret {
    Block,
    Underline,
    Beam,
    Hidden,
}

/// Everything about a run's appearance except its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunStyle {
    pub foreground: Paint,
    pub background: Paint,
    pub underline: Underline,
    /// Set when the run carries its own underline colour; `None` means use
    /// the foreground.
    pub underline_color: Option<Paint>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub strikethrough: bool,
    /// Foreground and background are to be swapped when drawing. Kept as a
    /// flag rather than pre-swapped, because a renderer may want to know.
    pub inverse: bool,
    /// The text is present but must not be drawn — what a shell uses while
    /// reading a password. The background is still painted, so the cell does
    /// not become a hole in a highlighted region.
    pub hidden: bool,
}

impl Default for RunStyle {
    fn default() -> Self {
        Self {
            foreground: Paint::Named(Name::Foreground),
            background: Paint::Named(Name::Background),
            underline: Underline::None,
            underline_color: None,
            bold: false,
            dim: false,
            italic: false,
            strikethrough: false,
            inverse: false,
            hidden: false,
        }
    }
}

/// A stretch of text on one row that looks the same all the way along, every
/// character of it covering the same number of columns.
///
/// Uniform width is part of the contract: a frontend draws a run as one
/// string and has to space that string to the grid from `columns /
/// characters`, which is a whole number of columns per character exactly when
/// the run does not mix widths. A row breaks where the width changes, as well
/// as where the style does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    /// How many columns the run covers. Not `text.count` — a wide character
    /// is one grapheme over two columns.
    pub columns: u32,
    pub style: RunStyle,
    /// Where each cell's text begins in `text`, in bytes, the first at 0;
    /// empty when every cell is one character. Glyphs are placed by these
    /// cells: the terminal's, not graphemes found again ([`Run::cells`]).
    pub boundaries: Vec<u32>,
}

impl Run {
    /// The byte range of each cell's text, left to right.
    pub fn cells(&self) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
        cells(&self.text, &self.boundaries)
    }
}

/// The byte range of each cell of `text` ([`Run::boundaries`]). Boundaries
/// that do not fall between characters end the cells there.
pub(crate) fn cells<'a>(
    text: &'a str,
    boundaries: &'a [u32],
) -> impl Iterator<Item = std::ops::Range<usize>> + 'a {
    let mut index = 0;
    let mut at = 0;
    std::iter::from_fn(move || {
        let rest = text.get(at..).filter(|rest| !rest.is_empty())?;
        let end = if boundaries.is_empty() {
            at + rest.chars().next().map_or(0, char::len_utf8)
        } else {
            index += 1;
            boundaries.get(index).map_or(text.len(), |end| *end as usize)
        };
        text.get(at..end)?;
        let cell = at..end;
        at = end;
        Some(cell)
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub runs: Vec<Run>,
}

/// A raster and its placement relative to the cell grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub rgba: std::sync::Arc<[u8]>,
    pub pixel_size: [u32; 2],
    pub cell: [i32; 2],
    pub cell_offset: [u32; 2],
    pub size: [u32; 2],
    pub source: [u32; 4],
    pub z: i32,
}

/// One frame: everything a renderer needs to draw the screen once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub columns: u32,
    pub rows: u32,
    pub cursor_row: u32,
    pub cursor_column: u32,
    pub cursor_shape: Caret,
    pub cursor_visible: bool,
    /// A full-screen program is running, so scrollback must not be shown.
    pub alternate_screen: bool,
    /// Lines between the bottom of this frame and the live screen. Zero means
    /// new output appears on what is being shown.
    pub viewport_offset: u32,
    /// How many lines of history exist behind the live screen.
    pub history_lines: u32,
    pub title: String,
    pub lines: Vec<Row>,
    pub images: Vec<Image>,
}

impl Frame {
    /// An empty frame of the given size in the default style.
    pub fn blank(columns: u32, rows: u32) -> Self {
        Self {
            columns,
            rows,
            cursor_row: 0,
            cursor_column: 0,
            cursor_shape: Caret::Block,
            cursor_visible: true,
            alternate_screen: false,
            viewport_offset: 0,
            history_lines: 0,
            title: String::new(),
            images: Vec::new(),
            lines: (0..rows)
                .map(|_| Row {
                    runs: vec![Run {
                        text: " ".repeat(columns as usize),
                        columns,
                        style: RunStyle::default(),
                        boundaries: Vec::new(),
                    }],
                })
                .collect(),
        }
    }
}
