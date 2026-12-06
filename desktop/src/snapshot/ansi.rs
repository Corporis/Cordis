//! Any terminal capture drawn as the app draws a terminal:
//! `CORDIS_SNAPSHOT_ANSI=<file> CORDIS_SNAPSHOT_ANSI_SIZE=<columns>x<rows>`
//! writes `ansi.png` and nothing else. The file is a terminal's bytes —
//! text and escape sequences, `tmux capture-pane -e -p` for one — fed to a
//! screen of that size; the picture is a terminal view just that size, in
//! the default dark appearance at the window's scale: the app's side
//! margin, the same over the first row, the last row on the bottom edge.

use cordis_core::terminal::ScreenSize;
use cordis_ui::Rect;
use gpui::{
    AppContext, HeadlessAppContext, IntoElement, Render, Styled, Window, div, px, rgb, size,
};

use super::samples;
use super::terminal::{self, Painter, Placed};

pub(super) fn draw(cx: &mut HeadlessAppContext, out: &std::path::Path, file: &str, grid: &str) {
    let grid = parse(grid).unwrap_or_else(|| {
        panic!("CORDIS_SNAPSHOT_ANSI_SIZE is <columns>x<rows>, as 120x40; got {grid:?}")
    });
    let bytes = std::fs::read(file).unwrap_or_else(|error| panic!("{file}: {error}"));
    let scale = super::scale(cx);
    let mut painter = Painter::new(terminal::style(true), scale);
    let (width, height) = painter.view_for(grid);
    let fill = terminal::backdrop(true);
    let window = cx
        .open_window(size(px(width), px(height)), move |_, cx| cx.new(|_| Fill(fill)))
        .expect("window");
    let placed = Placed {
        rect: Rect { x: 0.0, y: 0.0, width, height },
        pixels: ((width * scale).round() as u32, (height * scale).round() as u32),
        grid,
    };
    let screen = terminal::screen(grid, &samples::captured(&bytes));
    super::capture(cx, window.into(), &out.join("ansi.png"), |image, width| {
        let rgba = painter.paint(&placed, &screen, None);
        terminal::lay(image, width, scale, &placed, &rgba, &[]);
    });
}

/// `120x40` as 120 columns and 40 rows.
fn parse(text: &str) -> Option<ScreenSize> {
    let (columns, rows) = text.trim().split_once(['x', 'X'])?;
    let (columns, rows) = (columns.parse().ok()?, rows.parse().ok()?);
    (columns > 0 && rows > 0).then(|| ScreenSize::new(columns, rows))
}

/// The window under the surface: the palette's background.
struct Fill(u32);

impl Render for Fill {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().size_full().bg(rgb(self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_columns_by_rows() {
        assert_eq!(parse("120x40"), Some(ScreenSize::new(120, 40)));
        assert_eq!(parse(" 32X60 "), Some(ScreenSize::new(32, 60)));
        assert_eq!(parse("0x40"), None);
        assert_eq!(parse("120"), None);
        assert_eq!(parse("ax40"), None);
    }
}
