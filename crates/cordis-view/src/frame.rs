//! A frontend contract frame, as the renderer draws it.
//!
//! `cordis-render` keeps its own frame types because it must not reach
//! `cordis-core`, which reaches `cordis-ssh` (spec §3). The conversion is a
//! field map, here where both are in reach.

use cordis_core::terminal::{Color, CursorShape, NamedColor, Style, Underline};
use cordis_core::{ScreenFrame, ScreenRow, StyledRun};
use cordis_render::{Caret, Frame, Image, Name, Paint, Row, Run, RunStyle};

/// `frame`, in the renderer's types.
pub fn frame_of(frame: ScreenFrame) -> Frame {
    Frame {
        columns: frame.columns,
        rows: frame.rows,
        cursor_row: frame.cursor_row,
        cursor_column: frame.cursor_column,
        cursor_shape: caret(frame.cursor_shape),
        cursor_visible: frame.cursor_visible,
        alternate_screen: frame.alternate_screen,
        viewport_offset: frame.viewport_offset,
        history_lines: frame.history_lines,
        title: frame.title,
        lines: frame.lines.into_iter().map(row).collect(),
        images: frame
            .images
            .iter()
            .map(|image| Image {
                rgba: image.pixels.rgba.clone(),
                pixel_size: image.pixels.size,
                cell: image.cell,
                cell_offset: image.cell_offset,
                size: image.size,
                source: image.source,
                z: image.z,
            })
            .collect(),
    }
}

fn row(row: ScreenRow) -> Row {
    Row { runs: row.runs.into_iter().map(run).collect() }
}

fn run(run: StyledRun) -> Run {
    Run {
        text: run.text,
        columns: run.columns,
        style: style(run.style),
        boundaries: run.boundaries,
    }
}

fn style(style: Style) -> RunStyle {
    RunStyle {
        foreground: paint(style.foreground),
        background: paint(style.background),
        underline: underline(style.underline),
        underline_color: style.underline_color.map(paint),
        bold: style.bold,
        dim: style.dim,
        italic: style.italic,
        strikethrough: style.strikethrough,
        inverse: style.inverse,
        hidden: style.hidden,
    }
}

fn caret(shape: CursorShape) -> Caret {
    match shape {
        CursorShape::Block => Caret::Block,
        CursorShape::Underline => Caret::Underline,
        CursorShape::Beam => Caret::Beam,
        CursorShape::Hidden => Caret::Hidden,
    }
}

fn paint(color: Color) -> Paint {
    match color {
        Color::Named(name) => Paint::Named(name_of(name)),
        Color::Indexed(index) => Paint::Indexed(index),
        Color::Rgb { red, green, blue } => Paint::Rgb { red, green, blue },
    }
}

fn name_of(name: NamedColor) -> Name {
    match name {
        NamedColor::Black => Name::Black,
        NamedColor::Red => Name::Red,
        NamedColor::Green => Name::Green,
        NamedColor::Yellow => Name::Yellow,
        NamedColor::Blue => Name::Blue,
        NamedColor::Magenta => Name::Magenta,
        NamedColor::Cyan => Name::Cyan,
        NamedColor::White => Name::White,
        NamedColor::BrightBlack => Name::BrightBlack,
        NamedColor::BrightRed => Name::BrightRed,
        NamedColor::BrightGreen => Name::BrightGreen,
        NamedColor::BrightYellow => Name::BrightYellow,
        NamedColor::BrightBlue => Name::BrightBlue,
        NamedColor::BrightMagenta => Name::BrightMagenta,
        NamedColor::BrightCyan => Name::BrightCyan,
        NamedColor::BrightWhite => Name::BrightWhite,
        NamedColor::Foreground => Name::Foreground,
        NamedColor::Background => Name::Background,
        NamedColor::Cursor => Name::Cursor,
    }
}

fn underline(value: Underline) -> cordis_render::Underline {
    match value {
        Underline::None => cordis_render::Underline::None,
        Underline::Single => cordis_render::Underline::Single,
        Underline::Double => cordis_render::Underline::Double,
        Underline::Curly => cordis_render::Underline::Curly,
        Underline::Dotted => cordis_render::Underline::Dotted,
        Underline::Dashed => cordis_render::Underline::Dashed,
    }
}

#[cfg(test)]
mod tests {
    use cordis_core::terminal::{Options, ScreenSize, Terminal};

    use super::*;

    /// Every field a renderer lays out against survives the map: the runs,
    /// their columns and colours, and the caret.
    #[test]
    fn a_frame_reaches_the_renderer_whole() {
        let mut terminal =
            Terminal::with_options(ScreenSize::new(20, 3), Options { scrollback_lines: 8 });
        terminal.feed("\x1b[31mred\x1b[0m 中\x1b]0;title\x07".as_bytes());
        let screen = ScreenFrame::of(&terminal.screen(), terminal.title().to_owned());
        let drawn = frame_of(screen.clone());

        assert_eq!((drawn.columns, drawn.rows), (20, 3));
        assert_eq!((drawn.cursor_row, drawn.cursor_column), (0, 6));
        assert_eq!(drawn.title, "title");
        let runs = &drawn.lines[0].runs;
        assert_eq!(runs.len(), screen.lines[0].runs.len());
        assert_eq!((runs[0].text.as_str(), runs[0].columns), ("red", 3));
        assert_eq!(runs[0].style.foreground, Paint::Named(Name::Red));
        assert!(runs.iter().any(|run| run.text == "中" && run.columns == 2));
    }
}
