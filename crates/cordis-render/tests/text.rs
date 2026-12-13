//! Pixel readback of whole frames: text, figures, decorations and the caret
//! drawn by the shared render pass into an offscreen target and read back.

use cordis_render::{
    Caret, FontMetrics, Frame, Overlay, Paint, Palette, RenderError, Row, Run, RunStyle,
    SurfaceSize, TerminalRenderer,
};

const SIZE: f32 = 26.0;

async fn renderer(size: SurfaceSize) -> Option<TerminalRenderer> {
    match TerminalRenderer::offscreen(size).await {
        Ok(renderer) => Some(renderer),
        // A machine with no GPU at all (a bare CI runner) has nothing to read.
        Err(RenderError::NoAdapter) => {
            eprintln!("readback: skipped, no GPU adapter on this machine");
            None
        }
        Err(error) => panic!("offscreen renderer: {error}"),
    }
}

fn run(text: &str, columns: u32, style: RunStyle) -> Run {
    Run { text: text.into(), columns, style, boundaries: Vec::new() }
}

fn frame(columns: u32, rows: u32, lines: Vec<(u32, Vec<Run>)>) -> Frame {
    let mut frame = Frame::blank(columns, rows);
    frame.cursor_visible = false;
    frame.cursor_shape = Caret::Hidden;
    for (row, runs) in lines {
        frame.lines[row as usize] = Row { runs };
    }
    frame
}

/// The pixels read back, and where the grid's cells are in them.
struct Shot {
    rgba: Vec<u8>,
    width: usize,
    metrics: FontMetrics,
    origin: (f32, f32),
}

impl Shot {
    fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        let at = (y * self.width + x) * 4;
        [self.rgba[at], self.rgba[at + 1], self.rgba[at + 2], self.rgba[at + 3]]
    }

    /// The pixels of a cell, by column and row, as `(x, y)`.
    fn cell(&self, column: u32, row: u32) -> impl Iterator<Item = (usize, usize)> {
        let left = (self.origin.0 + self.metrics.cell_x(column)) as usize;
        let top = (self.origin.1 + self.metrics.cell_y(row)) as usize;
        let (width, height) = (self.metrics.cell_width as usize, self.metrics.line_height as usize);
        (top..top + height).flat_map(move |y| (left..left + width).map(move |x| (x, y)))
    }

    /// How many of a cell's pixels differ from `page`.
    fn ink(&self, column: u32, row: u32, page: [u8; 4]) -> usize {
        self.cell(column, row).filter(|(x, y)| self.pixel(*x, *y) != page).count()
    }
}

async fn draw(
    size: SurfaceSize,
    padding: Option<f32>,
    frame: &Frame,
    palette: &Palette,
) -> Option<Shot> {
    let mut renderer = renderer(size).await?;
    renderer.set_padding(padding);
    let metrics = renderer.measure(SIZE).expect("measure");
    assert!(renderer.draw_frame(frame, palette, &Overlay::default(), SIZE).expect("draw"));
    let rgba = renderer.read_pixels().expect("read pixels");
    let grid = (metrics.cells_width(frame.columns), metrics.cell_y(frame.rows));
    let origin = padding.map_or((0.0, 0.0), |inset| {
        cordis_render::Placement { inset, width: size.width as f32, height: size.height as f32 }
            .origin(grid.0, grid.1)
    });
    Some(Shot { rgba, width: size.width as usize, metrics, origin })
}

fn page(palette: &Palette) -> [u8; 4] {
    palette.background.to_bytes()
}

/// A prompt's branch icon is an em wide in a cell of six tenths. Drawn at its
/// own advance it pushed `main` a column right, and the run's clip cut the
/// `n`. Each glyph is on its own cell: the `n` is in the sixth, and nothing
/// is past the run.
#[tokio::test]
async fn a_glyph_wider_than_its_cell_leaves_the_rest_of_its_run_on_their_cells() {
    let palette = Palette::dark();
    let size = SurfaceSize { width: 320, height: 64 };
    for text in ["\u{E0A0} main", "a\u{2460}bcd "] {
        let columns = text.chars().count() as u32;
        let frame = frame(10, 1, vec![(0, vec![run(text, columns, RunStyle::default())])]);
        let Some(shot) = draw(size, None, &frame, &palette).await else { return };
        let page = page(&palette);
        for (column, character) in text.chars().enumerate() {
            if !character.is_whitespace() {
                assert!(shot.ink(column as u32, 0, page) > 0, "{text}: {character} not drawn");
            }
        }
        for column in columns..10 {
            assert_eq!(shot.ink(column, 0, page), 0, "{text}: ink past the run at {column}");
        }
    }
}

/// With a margin, the grid starts on a whole pixel: a figure and the cell
/// background beside it cover the same rows.
#[tokio::test]
async fn figures_and_backgrounds_cover_the_same_pixels() {
    let palette = Palette::dark();
    let red = Paint::Rgb { red: 255, green: 0, blue: 0 };
    let background = RunStyle { background: red, ..RunStyle::default() };
    let foreground = RunStyle { foreground: red, ..RunStyle::default() };
    let lines = vec![(3, vec![run("  ", 2, background), run("\u{2588}", 1, foreground)])];
    let frame = frame(12, 7, lines);
    let size = SurfaceSize { width: 200, height: 260 };
    let Some(shot) = draw(size, Some(3.5), &frame, &palette).await else { return };
    let red_rows = |x: usize| -> Vec<usize> {
        (0..260)
            .filter(|&y| {
                let [r, g, ..] = shot.pixel(x, y);
                r > 200 && g < 60
            })
            .collect()
    };
    let cell = |column: u32| (shot.origin.0 + shot.metrics.cell_x(column)) as usize + 2;
    let (beside, block) = (red_rows(cell(0)), red_rows(cell(2)));
    assert!(!beside.is_empty());
    assert_eq!(beside, block, "the background and the block cover the same rows");
}

/// A faint line is as faint where its arms meet as along them.
#[tokio::test]
async fn a_translucent_line_has_no_darker_joints() {
    let mut palette = Palette::dark();
    palette.foreground = palette.foreground.with_alpha(0.5);
    let style = RunStyle { dim: true, ..RunStyle::default() };
    let frame = frame(8, 3, vec![(1, vec![run("────────", 8, style)])]);
    let size = SurfaceSize { width: 200, height: 120 };
    let Some(shot) = draw(size, None, &frame, &palette).await else { return };
    let page = page(&palette);
    let y = (0..shot.metrics.line_height as usize)
        .map(|y| y + shot.metrics.cell_y(1) as usize)
        .find(|&y| shot.pixel(2, y) != page)
        .expect("a line");
    let across: Vec<[u8; 4]> =
        (0..shot.metrics.cells_width(8) as usize).map(|x| shot.pixel(x, y)).collect();
    assert!(across.iter().all(|pixel| *pixel == across[0]), "one shade all along: {across:?}");
}

/// The character under a block caret can still be read: the block is solid,
/// and the character is drawn over it in a colour of its own.
#[tokio::test]
async fn the_character_under_a_block_caret_is_drawn_over_it() {
    let palette = Palette::dark();
    let mut frame = frame(4, 1, vec![(0, vec![run("W", 1, RunStyle::default())])]);
    frame.cursor_visible = true;
    frame.cursor_shape = Caret::Block;
    let size = SurfaceSize { width: 120, height: 40 };
    let Some(shot) = draw(size, None, &frame, &palette).await else { return };
    let caret = palette.cursor.with_alpha(1.0).to_bytes();
    let pixels: Vec<[u8; 4]> = shot.cell(0, 0).map(|(x, y)| shot.pixel(x, y)).collect();
    let solid = pixels.iter().filter(|pixel| **pixel == caret).count();
    let lettered = pixels.iter().filter(|pixel| pixel[0].abs_diff(caret[0]) > 80).count();
    assert!(solid > pixels.len() / 2, "the block is solid");
    assert!(lettered > pixels.len() / 20, "and the W reads on it: {lettered} pixels");
}

/// What a renderer draws for `frame` from nothing, every row prepared.
async fn drawn_anew(size: SurfaceSize, frame: &Frame, palette: &Palette) -> Option<Vec<u8>> {
    let mut renderer = renderer(size).await?;
    renderer.measure(SIZE).expect("measure");
    assert!(renderer.draw_update(frame, palette, &Overlay::default(), SIZE, None).expect("draw"));
    Some(renderer.read_pixels().expect("read pixels"))
}

/// A row that changes is drawn alone; the rows that did not keep their
/// glyphs. The screen is still what drawing the whole frame anew draws —
/// across the frames that prepare every row again and trim the atlas too.
#[tokio::test]
async fn rows_that_did_not_change_keep_their_glyphs_and_their_place() {
    // Rows in three groups of the renderer's, the spinner's in the second.
    let size = SurfaceSize { width: 420, height: 480 };
    let palette = Palette::dark();
    let plain = RunStyle::default();
    let bold = RunStyle { bold: true, ..RunStyle::default() };
    let first = frame(
        24,
        20,
        vec![
            (0, vec![run("cargo build --release", 21, plain)]),
            (3, vec![run("中文 and ascii", 13, plain)]),
            (9, vec![run("✻ Working… (1.0s)", 17, bold)]),
            (12, vec![run("tokens in, tokens out", 21, plain)]),
            (19, vec![run("> esc to interrupt", 18, plain)]),
        ],
    );
    let Some(mut renderer) = renderer(size).await else { return };
    renderer.measure(SIZE).expect("measure");
    let overlay = Overlay::default();
    assert!(renderer.draw_update(&first, &palette, &overlay, SIZE, None).expect("draw"));
    let mut shown = first.clone();
    // Past the frames after which every row is prepared again and trimmed.
    for step in 0..130_u32 {
        let spinner = ['✻', '✽', '✶', '✳'][step as usize % 4];
        shown.lines[9] =
            Row { runs: vec![run(&format!("{spinner} Working… ({step}.0s)"), 17, bold)] };
        assert!(renderer.draw_update(&shown, &palette, &overlay, SIZE, Some(&[9])).expect("draw"));
    }
    let partial = renderer.read_pixels().expect("read pixels");
    let Some(whole) = drawn_anew(size, &shown, &palette).await else { return };
    assert!(partial == whole, "a row drawn alone differs from the frame drawn whole");
    // A row that changes back draws what it drew before.
    assert!(renderer.draw_update(&first, &palette, &overlay, SIZE, Some(&[9])).expect("draw"));
    let back = renderer.read_pixels().expect("read pixels");
    let Some(first_whole) = drawn_anew(size, &first, &palette).await else { return };
    assert!(back == first_whole, "the first frame, drawn again a row at a time, differs");
    // Shown again with no damage named, as a view coming back on screen is.
    assert!(renderer.draw_update(&first, &palette, &overlay, SIZE, None).expect("draw"));
    let again = renderer.read_pixels().expect("read pixels");
    assert!(again == first_whole, "the frame drawn again whole differs");
}

/// The rows of a cell that hold ink, first and last, and how much there is.
fn ink_extent(shot: &Shot, column: u32, page: [u8; 4]) -> Option<(usize, usize, usize)> {
    let inked: Vec<usize> =
        shot.cell(column, 0).filter(|(x, y)| shot.pixel(*x, *y) != page).map(|(_, y)| y).collect();
    Some((*inked.iter().min()?, *inked.iter().max()?, inked.len()))
}

/// iOS ships PingFang with Apple's `hvgl` outlines only, which swash cannot
/// read; CoreText outlines its glyphs instead. A Mac keeps such a copy
/// (`.PingFang UI SC`) beside the downloadable PingFang swash reads, so the
/// two are drawn side by side: the same Chinese, on the same rows, with
/// about as much ink, and heavier in bold.
#[tokio::test]
async fn chinese_in_a_face_only_the_platform_outlines_is_drawn() {
    let installed =
        |family: &str| cordis_render::font_faces().iter().any(|face| face.family == family);
    if !installed(".PingFang UI SC") || !installed("PingFang SC") {
        eprintln!("readback: skipped, no hvgl PingFang beside a readable one");
        return;
    }
    let palette = Palette::dark();
    let page = page(&palette);
    let size = SurfaceSize { width: 200, height: 60 };
    let mut drawn = Vec::new();
    for (wide, bold) in
        [(".PingFang UI SC", false), ("PingFang SC", false), (".PingFang UI SC", true)]
    {
        let Some(mut renderer) = renderer(size).await else { return };
        renderer.set_fonts(String::new(), wide.to_owned());
        let metrics = renderer.measure(SIZE).expect("measure");
        let style = RunStyle { bold, ..RunStyle::default() };
        let frame = frame(6, 1, vec![(0, vec![run("这们", 4, style)])]);
        assert!(renderer.draw_frame(&frame, &palette, &Overlay::default(), SIZE).expect("draw"));
        let shot = Shot {
            rgba: renderer.read_pixels().expect("read pixels"),
            width: size.width as usize,
            metrics,
            origin: (0.0, 0.0),
        };
        let extent = |column| ink_extent(&shot, column, page);
        let glyphs = [extent(0).or(extent(1)), extent(2).or(extent(3))];
        assert!(glyphs.iter().all(Option::is_some), "{wide}: {glyphs:?}");
        assert_eq!(shot.ink(4, 0, page) + shot.ink(5, 0, page), 0, "{wide}: ink past the run");
        drawn.push(glyphs.map(Option::unwrap));
    }
    let [outlined, read, bold] = [drawn[0], drawn[1], drawn[2]];
    for ((top, bottom, ink), (read_top, read_bottom, read_ink)) in outlined.into_iter().zip(read) {
        assert!(
            top.abs_diff(read_top) <= 1 && bottom.abs_diff(read_bottom) <= 1,
            "{outlined:?} {read:?}"
        );
        let ratio = ink as f32 / read_ink as f32;
        assert!((0.8..1.25).contains(&ratio), "as much ink: {outlined:?} {read:?}");
    }
    assert!(bold[0].2 > outlined[0].2, "bold is heavier: {bold:?} {outlined:?}");
}

/// Simplified Chinese in the default faces is drawn, every character of it.
/// An iPhone has no face swash reads with `这` or `们` in it: its PingFang
/// is `hvgl` only, and Hiragino, the face swash can read, lacks a third of
/// simplified Chinese. Drawn through CoreText's outlines, none is lost.
#[tokio::test]
async fn simplified_chinese_in_the_default_faces_is_drawn_whole() {
    if !cfg!(target_vendor = "apple") {
        // Elsewhere the faces are whatever the machine installed.
        return;
    }
    let palette = Palette::dark();
    let text = "这们说发问题连接终端错误";
    let columns = 2 * text.chars().count() as u32;
    let frame = frame(columns + 2, 1, vec![(0, vec![run(text, columns, RunStyle::default())])]);
    let size = SurfaceSize { width: 640, height: 60 };
    let Some(shot) = draw(size, None, &frame, &palette).await else { return };
    let page = page(&palette);
    for (index, character) in text.chars().enumerate() {
        let column = 2 * index as u32;
        let ink = shot.ink(column, 0, page) + shot.ink(column + 1, 0, page);
        assert!(ink > 40, "{character} not drawn: {ink} pixels");
    }
}
