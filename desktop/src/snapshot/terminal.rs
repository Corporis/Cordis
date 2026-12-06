//! A terminal's screen as its view draws it, off screen: bytes fed to the
//! app's engine (`cordis-terminal`), the frame it gives handed to the app's
//! renderer (`cordis-render`) with the palette and margin a `TerminalView`
//! draws with, and the pixels read back. No session, no shell, no network.
//!
//! In a window the surface is a layer over GPUI's drawing, with a hole
//! where something is drawn over the terminal. A picture is put together
//! the same way: the window is captured, and each terminal's pixels laid
//! over its rect, around the holes.

use cordis_core::ScreenFrame;
use cordis_core::terminal::{Link, Position, ScreenSize, Terminal};
use cordis_desktop_core::quick::TerminalAppearance;
use cordis_ui::Rect;
use cordis_view::render::{
    CellSpan, FontMetrics, Overlay, Placement, SurfaceSize, TerminalRenderer,
};
use cordis_view::{Fonts, TerminalStyle};

/// The most a sample screen holds, as `TerminalView` caps a grid.
const MAX_COLUMNS: f32 = 1000.0;
const MAX_ROWS: f32 = 500.0;

/// The renderer a view would draw with, at one window's scale.
pub(super) struct Painter {
    renderer: TerminalRenderer,
    style: TerminalStyle,
    scale: f32,
    metrics: FontMetrics,
}

/// One terminal laid out in its rect: its grid, and the surface it fills.
pub(super) struct Placed {
    /// The rect in window points.
    pub rect: Rect,
    /// The surface, in pixels: the rect at the window's scale.
    pub pixels: (u32, u32),
    pub grid: ScreenSize,
}

impl Painter {
    /// An off-screen target on this Mac's GPU, in `style`'s face and size.
    pub(super) fn new(style: TerminalStyle, scale: f32) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread().build().expect("runtime");
        let size = SurfaceSize { width: 1, height: 1 };
        let mut renderer = runtime
            .block_on(TerminalRenderer::offscreen(size))
            .expect("an off-screen renderer on this Mac's GPU");
        renderer.set_fonts(style.fonts.primary.clone(), style.fonts.wide.clone());
        renderer.set_padding(Some(style.padding * scale));
        let metrics = renderer.measure(style.font_points * scale).expect("measure the face");
        Self { renderer, style, scale, metrics }
    }

    pub(super) fn scale(&self) -> f32 {
        self.scale
    }

    /// The grid a view at `rect` fits: columns across what the side
    /// margins leave, rows down the whole height (`Grid::fitted`).
    pub(super) fn place(&self, rect: Rect) -> Placed {
        let pixels =
            ((rect.width * self.scale).round() as u32, (rect.height * self.scale).round() as u32);
        let margin = self.style.padding * self.scale * 2.0;
        let fitted = |extent: f32, pitch: f32, cap: f32| (extent / pitch).floor().clamp(1.0, cap);
        let columns = fitted(pixels.0 as f32 - margin, self.metrics.cell_width, MAX_COLUMNS);
        let rows = fitted(pixels.1 as f32, self.metrics.line_height, MAX_ROWS);
        Placed { rect, pixels, grid: ScreenSize::new(columns as u16, rows as u16) }
    }

    /// The smallest view whose grid is `grid`, in points: the side margins,
    /// the same margin over the first row, and the last row on the bottom edge.
    pub(super) fn view_for(&self, grid: ScreenSize) -> (f32, f32) {
        let inset = self.style.padding * self.scale;
        let width = f32::from(grid.columns) * self.metrics.cell_width + 2.0 * inset;
        let height = f32::from(grid.rows) * self.metrics.line_height + inset;
        ((width / self.scale).ceil(), (height / self.scale).ceil())
    }

    /// The cell at `row` and `column` of `placed`, in window points.
    pub(super) fn cell(&self, placed: &Placed, row: u16, column: u16) -> Rect {
        let metrics = &self.metrics;
        let placement = Placement {
            inset: self.style.padding * self.scale,
            width: placed.pixels.0 as f32,
            height: placed.pixels.1 as f32,
        };
        let (left, top) = placement.origin(
            f32::from(placed.grid.columns) * metrics.cell_width,
            f32::from(placed.grid.rows) * metrics.line_height,
        );
        Rect {
            x: placed.rect.x + (left + f32::from(column) * metrics.cell_width) / self.scale,
            y: placed.rect.y + (top + f32::from(row) * metrics.line_height) / self.scale,
            width: metrics.cell_width / self.scale,
            height: metrics.line_height / self.scale,
        }
    }

    /// `bytes` on a screen the size `placed` fits, drawn as its surface
    /// draws it — `hovered`'s link underlined, as the pointer resting on it
    /// leaves it — and read back as RGBA.
    pub(super) fn paint(
        &mut self,
        placed: &Placed,
        terminal: &Terminal,
        hovered: Option<&Link>,
    ) -> Vec<u8> {
        let frame = ScreenFrame::of(&terminal.screen(), terminal.title().to_owned());
        let (_, link_color) = self.style.overlay_colors();
        let overlay = Overlay {
            link_underlines: hovered
                .iter()
                .flat_map(|link| &link.spans)
                .map(|span| CellSpan {
                    row: span.row.into(),
                    start: span.start.into(),
                    end: span.end.into(),
                })
                .collect(),
            link_color,
            ..Overlay::default()
        };
        let (width, height) = placed.pixels;
        self.renderer.resize(SurfaceSize { width, height });
        let font = self.style.font_points * self.scale;
        let palette = self.style.render_palette();
        self.renderer
            .draw_frame(&cordis_view::frame_of(frame), &palette, &overlay, font)
            .expect("draw the frame");
        self.renderer.read_pixels().expect("read the frame back")
    }
}

/// How a terminal is drawn with the default appearance, in the renderer's
/// own face: what a new install draws, read from no settings.
pub(super) fn style(dark: bool) -> TerminalStyle {
    let accent = super::ink(dark).accent;
    crate::pane::style_in(TerminalAppearance::default(), dark, accent, Fonts::default())
}

/// The palette's background under the terminals.
pub(super) fn backdrop(dark: bool) -> u32 {
    crate::pane::backdrop(TerminalAppearance::default(), dark).0
}

/// A screen of `grid` with `bytes` fed to it, as a shell's output arrives.
pub(super) fn screen(grid: ScreenSize, bytes: &[u8]) -> Terminal {
    let mut terminal = Terminal::new(grid);
    terminal.feed(bytes);
    terminal
}

/// The link under `row` and `column`, when the terminal finds one there.
pub(super) fn link_at(terminal: &Terminal, row: u16, column: u16) -> Option<Link> {
    terminal.link_at(Position::new(row, column)).filter(cordis_view::links::can_open)
}

/// Lays `rgba`, a surface of `placed`, over a window's capture `target`
/// (`width` pixels across), except where `holes` are: what is drawn over
/// the terminal shows through, as the surface leaves it.
pub(super) fn lay(
    target: &mut [u8],
    width: u32,
    scale: f32,
    placed: &Placed,
    rgba: &[u8],
    holes: &[Rect],
) {
    let x0 = (placed.rect.x * scale).round() as i64;
    let y0 = (placed.rect.y * scale).round() as i64;
    let height = (target.len() / 4) as i64 / i64::from(width);
    let holed = |x: i64, y: i64| {
        let (x, y) = (x as f32 / scale, y as f32 / scale);
        holes.iter().any(|hole| hole.contains(x, y))
    };
    let (columns, rows) = placed.pixels;
    for row in 0..i64::from(rows) {
        let y = y0 + row;
        if !(0..height).contains(&y) {
            continue;
        }
        for column in 0..i64::from(columns) {
            let x = x0 + column;
            if !(0..i64::from(width)).contains(&x) || holed(x, y) {
                continue;
            }
            let from = ((row * i64::from(columns) + column) * 4) as usize;
            let to = ((y * i64::from(width) + x) * 4) as usize;
            target[to..to + 4].copy_from_slice(&rgba[from..from + 4]);
        }
    }
}
