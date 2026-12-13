use glyphon::fontdb;

use super::*;

/// A run of `text` whose cells are `boundaries` (empty: a character each),
/// `per_cell` columns of `pitch` pixels each.
pub(crate) fn text_run(text: &str, boundaries: Vec<u32>, per_cell: u32, pitch: f32) -> TextRun {
    let cells = crate::frame::cells(text, &boundaries).count() as u32;
    let height = (26.0f32 * 1.2).round();
    TextRun {
        font_size: 26.0,
        cell_width: pitch,
        x: 0.0,
        y: 0.0,
        width: pitch * (cells * per_cell) as f32,
        height,
        text: text.to_owned(),
        columns: cells * per_cell,
        boundaries,
        baseline: (height * 0.8).round(),
        color: Rgba::new(1.0, 1.0, 1.0, 1.0),
        bold: false,
        italic: false,
    }
}

/// Every glyph drawn, as its cluster's text, its face, and where it starts
/// and ends across the run.
pub(crate) struct Drawn {
    pub(crate) text: String,
    /// The cells it was shaped from, by index.
    pub(crate) cells: Range<usize>,
    pub(crate) font: fontdb::ID,
    pub(crate) glyph: u16,
    #[cfg(any(target_os = "macos", windows))]
    pub(crate) font_size: f32,
    pub(crate) left: f32,
    pub(crate) right: f32,
    /// Where its piece's baseline is, from the row's top.
    #[cfg(any(target_os = "macos", windows))]
    pub(crate) baseline: f32,
}

pub(crate) fn drawn(
    fonts: &mut FontSystem,
    run: &TextRun,
    primary: &str,
    wide: &str,
) -> Vec<Drawn> {
    let cells: Vec<Range<usize>> = crate::frame::cells(&run.text, &run.boundaries).collect();
    let cell_of = |byte: usize| cells.partition_point(|cell| cell.start <= byte).saturating_sub(1);
    let shaped = shape(fonts, run, primary, wide);
    let mut out = Vec::new();
    for piece in &shaped.pieces {
        for line in piece.buffer.layout_runs() {
            for glyph in line.glyphs {
                let (start, end) = (piece.start + glyph.start, piece.start + glyph.end);
                out.push(Drawn {
                    text: run.text[start..end].to_owned(),
                    cells: cell_of(start)..cell_of(end - 1) + 1,
                    font: glyph.font_id,
                    glyph: glyph.glyph_id,
                    #[cfg(any(target_os = "macos", windows))]
                    font_size: glyph.font_size,
                    left: piece.left + glyph.x,
                    right: piece.left + glyph.x + glyph.w,
                    #[cfg(any(target_os = "macos", windows))]
                    baseline: piece.baseline.unwrap_or(run.baseline),
                });
            }
        }
    }
    out
}

/// Every glyph starts in the cells it came from and stays in them, and
/// every cell that is not blank has one.
fn assert_on_cells(text: &str, drawn: &[Drawn], cells: usize, width: f32) {
    for glyph in drawn {
        let (left, right) = (glyph.cells.start as f32 * width, glyph.cells.end as f32 * width);
        assert!(
            glyph.left >= left - SLACK && glyph.right <= right + SLACK,
            "{text}: {:?} drawn at {}..{} for the cells {left}..{right}",
            glyph.text,
            glyph.left,
            glyph.right
        );
    }
    for cell in 0..cells {
        assert!(
            drawn.iter().any(|glyph| glyph.cells.contains(&cell)),
            "{text}: cell {cell} is not drawn"
        );
    }
}

/// A prompt's branch icon is an em wide in a cell of six tenths: drawn at
/// its own advance it pushed `main` a column right and the last letter
/// past the run, where the clip dropped it.
#[test]
fn a_wide_fallback_glyph_is_fitted_to_its_cell_and_the_rest_keep_theirs() {
    let mut fonts = crate::fonts::snapshot();
    for text in ["\u{E0A0} main", "a\u{2460}bcd", "\u{F07B}\u{F015} x"] {
        let run = text_run(text, Vec::new(), 1, 16.0);
        let drawn = drawn(&mut fonts, &run, "", "");
        assert_on_cells(text, &drawn, text.chars().count(), 16.0);
        for glyph in &drawn {
            assert!(glyph.right <= run.width + SLACK, "{text}: {:?} past the run", glyph.text);
        }
    }
}

/// The terminal's cells are used, not graphemes: a combining mark is in its
/// letter's cell, so the letter after it is in the next.
#[test]
fn glyphs_go_to_the_terminal_s_cells_not_to_graphemes() {
    let mut fonts = crate::fonts::snapshot();
    let run = text_run("e\u{301}xy", vec![0, 3, 4], 1, 16.0);
    assert_on_cells("e\u{301}xy", &drawn(&mut fonts, &run, "", ""), 3, 16.0);

    // Four cells, three graphemes: the last of them must end in the fourth.
    let text = "नमस्ते";
    let starts: Vec<u32> = ["न", "म", "स्", "ते"]
        .iter()
        .scan(0, |at, cell| {
            let start = *at;
            *at += cell.len() as u32;
            Some(start)
        })
        .collect();
    let run = text_run(text, starts, 1, 16.0);
    assert_on_cells(text, &drawn(&mut fonts, &run, "", ""), 4, 16.0);
}

/// Hebrew is shown in the order it was written, as terminals show it: the
/// first letter in the first cell.
#[test]
fn right_to_left_text_keeps_its_cells_in_logical_order() {
    let mut fonts = crate::fonts::snapshot();
    let text = "שלום";
    let drawn = drawn(&mut fonts, &text_run(text, Vec::new(), 1, 16.0), "", "");
    assert_on_cells(text, &drawn, 4, 16.0);
    let first = drawn.iter().find(|glyph| glyph.text == "ש").expect("shin");
    assert!(first.left < 16.0, "the first letter in the first cell: {}", first.left);

    // What follows right-to-left text keeps its own cells, every letter.
    let text = "\u{5E9}\u{5DC} \u{645}\u{631}\u{62D}\u{628}\u{627} |end";
    let glyphs = self::drawn(&mut fonts, &text_run(text, Vec::new(), 1, 16.0), "", "");
    assert_on_cells(text, &glyphs, text.chars().count(), 16.0);
    for (column, character) in text.chars().enumerate().filter(|(_, c)| !c.is_whitespace()) {
        assert!(
            glyphs.iter().any(|glyph| glyph.cells.start == column),
            "{character} in column {column}: {:?}",
            glyphs.iter().map(|glyph| (&glyph.text, glyph.cells.clone())).collect::<Vec<_>>()
        );
    }
}

/// A colour emoji is taller than the row: scaled until it fits, not cut.
#[test]
#[cfg(any(target_os = "macos", windows))]
fn an_emoji_is_scaled_into_its_two_cells() {
    let mut fonts = crate::fonts::snapshot();
    let wide = wide_face(&fonts, "", "");
    let run = text_run("😀👍", Vec::new(), 2, 16.0);
    let drawn = drawn(&mut fonts, &run, "", &wide);
    assert_on_cells("😀👍", &drawn, 2, 32.0);
    for glyph in &drawn {
        let (above, below) = fonts
            .db()
            .with_face_data(glyph.font, |data, index| {
                let face = ttf_parser::Face::parse(data, index).unwrap();
                let scale = glyph.font_size / f32::from(face.units_per_em());
                (f32::from(face.ascender()) * scale, -f32::from(face.descender()) * scale)
            })
            .unwrap();
        assert!(glyph.baseline - above >= -1.0, "{}: top cut", glyph.text);
        assert!(glyph.baseline + below <= run.height + 1.0, "{}: bottom cut", glyph.text);
    }
}

/// `U+FE0E` asks for text: a record button in one column is a glyph of the
/// line, not a blue square.
#[test]
#[cfg(any(target_os = "macos", windows))]
fn a_text_presentation_selector_draws_text() {
    let mut fonts = crate::fonts::snapshot();
    for (text, per_cell) in [("⏺\u{FE0E}", 1), ("⚡\u{FE0E}", 2)] {
        let run = text_run(text, vec![0], per_cell, 16.0);
        let wide = wide_face(&fonts, "", "");
        for glyph in drawn(&mut fonts, &run, "", &wide) {
            let face = fonts.db().face(glyph.font).unwrap().post_script_name.clone();
            if glyph.text.contains(['⏺', '⚡']) {
                assert!(!crate::system_fonts::is_emoji_face(&face), "{text} drawn in {face}");
                assert_ne!(glyph.glyph, 0, "{text} drawn as a box in {face}");
            }
        }
    }
}

/// JetBrains Mono's ligatures are contextual alternates a column each:
/// they stay on the grid, in one piece.
#[test]
fn ligatures_stay_on_the_grid() {
    let mut fonts = crate::fonts::snapshot();
    if !covers(fonts.db(), "JetBrains Mono", 'M') {
        return;
    }
    let text = "->=!=www fi ==> |>";
    let run = text_run(text, Vec::new(), 1, 16.0);
    assert_eq!(shape(&mut fonts, &run, "JetBrains Mono", "").pieces.len(), 1);
    for glyph in drawn(&mut fonts, &run, "JetBrains Mono", "") {
        let column = glyph.cells.start as f32;
        assert!((glyph.left - column * 16.0).abs() <= SLACK, "{:?} at {}", glyph.text, glyph.left);
    }
}

/// A family with no bold face is drawn twice, a pixel apart.
#[test]
fn bold_without_a_bold_face_is_drawn_twice() {
    let mut fonts = crate::fonts::snapshot();
    let mut run = text_run("bold", Vec::new(), 1, 16.0);
    run.bold = true;
    assert_eq!(shape(&mut fonts, &run, "", "").embolden, 0.0, "the default has a bold face");
    assert!(shape(&mut fonts, &run, SYMBOLS, "").embolden >= 1.0);
}

const SYMBOLS: &str = crate::fonts::SYMBOLS_FAMILY;

fn xs(text: &str, pitch: f32) -> Vec<f32> {
    let mut fonts = crate::fonts::snapshot();
    let per_cell = if pitch > 12.0 { 2 } else { 1 };
    let run = text_run(text, Vec::new(), per_cell, pitch / per_cell as f32);
    drawn(&mut fonts, &run, "", "").iter().map(|glyph| glyph.left).collect()
}

#[test]
fn a_tab_stays_in_its_own_cell() {
    let pitch = 8.0;
    // The spaces are the columns the cursor jumped. The tab must not jump
    // again, or TEXT is drawn past the end of the run and clipped.
    let text = "S1\t     TEXT";
    let xs = xs(text, pitch);
    assert_eq!(xs.len(), text.chars().count(), "xs {xs:?}");
    for (i, x) in xs.iter().enumerate() {
        let expect = i as f32 * pitch;
        assert!((x - expect).abs() < 0.51, "glyph {i} at {x} expected {expect}");
    }
}

#[test]
fn shaped_glyphs_stay_on_the_cell_pitch() {
    let pitch = 8.0;
    let xs = xs("PS C:\\Users\\Roy> hello", pitch);
    for (i, x) in xs.iter().enumerate() {
        let expect = i as f32 * pitch;
        assert!((x - expect).abs() < 0.51, "glyph {i} at {x} expected {expect}");
    }
    let wide = self::xs("你好", pitch * 2.0);
    assert_eq!(wide.len(), 2, "wide xs {wide:?}");
    for (i, x) in wide.iter().enumerate() {
        let expect = i as f32 * pitch * 2.0;
        assert!((x - expect).abs() < 0.51, "wide glyph {i} at {x} expected {expect}");
    }
}

/// A git branch, a folder, Rust's logo and a Material icon, as a prompt
/// prints them: the bundled face draws each, whatever face the run is in,
/// and none of them comes from a system font's private codes.
#[test]
fn nerd_font_icons_are_drawn_from_the_bundled_face() {
    let mut fonts = crate::fonts::snapshot();
    let icons = "\u{E0A0}\u{F07B}\u{E7A8}\u{F0001}";
    let primaries: &[&str] = if cfg!(target_os = "macos") { &["", "Menlo"] } else { &[""] };
    for primary in primaries {
        let run = text_run(icons, Vec::new(), 1, 16.0);
        for glyph in drawn(&mut fonts, &run, primary, "") {
            assert_ne!(glyph.glyph, 0, "{primary:?}: {:?} is a box", glyph.text);
            assert!(
                face_matches(&fonts, glyph.font, SYMBOLS),
                "{primary:?}: {:?} from {:?}",
                glyph.text,
                fonts.db().face(glyph.font).map(|face| &face.post_script_name)
            );
        }
    }
    assert!(
        !crate::fonts::font_faces().iter().any(|face| face.family == SYMBOLS),
        "the bundled face is not one to pick"
    );
}

#[test]
fn unique_face_id_keeps_its_own_weight_when_the_run_is_bold() {
    let language = fontdb::Language::English_UnitedStates;
    let face = |families: Vec<&str>, postscript: &str, weight: fontdb::Weight| fontdb::FaceInfo {
        id: fontdb::ID::dummy(),
        source: fontdb::Source::Binary(std::sync::Arc::new(Vec::<u8>::new())),
        index: 0,
        families: families.into_iter().map(|name| (name.to_owned(), language)).collect(),
        post_script_name: postscript.to_owned(),
        style: fontdb::Style::Normal,
        weight,
        stretch: fontdb::Stretch::Normal,
        monospaced: true,
    };
    let mut db = fontdb::Database::new();
    db.push_face_info(face(
        vec!["Menlo", "Menlo-Regular"],
        "Menlo-Regular",
        fontdb::Weight::NORMAL,
    ));
    db.push_face_info(face(vec!["Menlo", "Menlo-Bold"], "Menlo-Bold", fontdb::Weight::BOLD));
    let fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
    assert_eq!(requested_weight(&fonts, "Menlo-Regular", true), Weight::NORMAL);
    assert_eq!(requested_weight(&fonts, "Menlo-Bold", false), Weight::BOLD);
    assert_eq!(requested_weight(&fonts, "Menlo", true), Weight::BOLD);
    assert_eq!(requested_weight(&fonts, "Menlo", false), Weight::NORMAL);
    assert_eq!(requested_weight(&fonts, "", true), Weight::BOLD);
}

/// With no font chosen, a line of Chinese was drawn character by character in
/// whichever monospaced face had each one: BIZ UDGothic, and Songti for the
/// simplified forms it lacks.
#[test]
#[cfg(target_os = "macos")]
fn chinese_is_one_face_at_one_size_whatever_the_primary() {
    let mut fonts = crate::fonts::snapshot();
    for primary in ["", "Menlo", "Menlo-Regular"] {
        let wide = wide_face(&fonts, primary, "");
        for bold in [false, true] {
            let mut run =
                text_run("审稿人如果想控制玻璃化对输运的影响，。「」", Vec::new(), 2, 15.65);
            run.bold = bold;
            let drawn = drawn(&mut fonts, &run, primary, &wide);
            for glyph in &drawn {
                assert!(
                    face_matches(&fonts, glyph.font, &wide),
                    "{primary:?} bold {bold}: {:?} is not in {wide}",
                    glyph.text
                );
                assert_eq!(glyph.font, drawn[0].font, "one weight");
                assert_eq!(glyph.font_size, run.font_size);
            }
        }
    }
}

#[test]
#[cfg(windows)]
fn a_windows_emoji_face_draws_color_emoji_and_keeps_chinese_on_its_cells() {
    use glyphon::cosmic_text::SwashContent;

    let mut fonts = crate::fonts::snapshot();
    let emoji = "Segoe UI Emoji";
    let run = text_run("😀", Vec::new(), 2, 10.0);
    let shaped = shape(&mut fonts, &run, "", emoji);
    let line = shaped.pieces[0].buffer.layout_runs().next().unwrap();
    let glyph = &line.glyphs[0];
    assert!(face_matches(&fonts, glyph.font_id, emoji));
    assert_ne!(glyph.glyph_id, 0);
    let mut swash = glyphon::SwashCache::new();
    let image = swash.get_image(&mut fonts, glyph.physical((0.0, 0.0), 1.0).cache_key);
    assert!(matches!(image, Some(image) if image.content == SwashContent::Color));

    if default_wide_face(&fonts, "").is_some() {
        let run = text_run("中文", Vec::new(), 2, 10.0);
        let drawn = drawn(&mut fonts, &run, "", emoji);
        assert_eq!(drawn.len(), 2);
        assert!(drawn.iter().all(|glyph| glyph.glyph != 0));
        assert!((drawn[1].left - 20.0).abs() < 0.51);
    }
}
