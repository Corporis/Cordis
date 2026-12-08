//! Whether the platform's fonts draw what a terminal is shown: every script
//! a person may read, the symbols prompts and agents print, and emoji.
//!
//! A character no face carries is drawn as a box (`.notdef`, glyph 0), and
//! nothing says so. This walks one line of each through the same shaping a
//! frame uses and fails on any box. Run with `--nocapture` to see which face
//! each character came from: the first thing to read when one looks wrong.
//!
//! Mac and Windows only, where the fonts are the system's and known. A Linux
//! runner has whatever its image installed.

#![cfg(any(target_os = "macos", windows))]

use unicode_segmentation::UnicodeSegmentation;

use crate::draw::{Rgba, TextRun};
use crate::renderer::{build_buffer, wide_face};

/// One line of each, and how many columns a character of it covers.
const SAMPLES: &[(&str, &str, u32)] = &[
    ("Latin", "Hello, Ångström, café, naïve, Œuvre", 1),
    ("Greek and Cyrillic", "αβγ ΔΣΩ Привет мир", 1),
    ("Science", "σ Ω ∇ Å μ₀ ℏ ∑ ∫ ≤ ≥ ≠ ∞ ±", 1),
    ("Arrows and marks", "→ ← ↑ ↓ ⇒ ✓ ✗ ✔ ✘ • … ★ ☆ ◆ ◇", 1),
    ("Prompts and agents", "❯ ❮ ➜ ◈ ⏺ ⎿ ⏵ ⏸ ⚡ ⚠ ⓘ", 1),
    ("Braille spinners", "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏", 1),
    ("Nerd Font icons", "\u{E0A0} \u{F07B} \u{F015} \u{E7A8} \u{EA60} \u{F0001} \u{F31B}", 1),
    // Drawn left to right, as every terminal does: shown, not laid out.
    ("Arabic", "مرحبا بالعالم", 1),
    ("Devanagari", "नमस्ते दुनिया", 1),
    ("Simplified Chinese", "文件管理与远程连接", 2),
    ("Traditional Chinese", "檔案管理與遠端連線", 2),
    ("Japanese", "ファイル管理と接続", 2),
    ("Korean", "파일관리및연결", 2),
    ("Full-width punctuation", "，。「」：！？", 2),
    ("Emoji", "😀👍🚀🔥✅❌", 2),
    ("Emoji sequences", "👍🏽👨‍👩‍👧‍👦🇸🇪", 2),
];

fn run(text: &str, columns: u32) -> TextRun {
    let cell = 16.0;
    let count = text.graphemes(true).count() as f32;
    TextRun {
        font_size: 26.0,
        cell_width: cell,
        x: 0.0,
        y: 0.0,
        width: cell * columns as f32 * count,
        height: 31.2,
        text: text.to_owned(),
        color: Rgba::new(1.0, 1.0, 1.0, 1.0),
        bold: false,
        italic: false,
        underline: false,
        underline_color: None,
        strikethrough: false,
    }
}

#[test]
fn the_platform_draws_every_script_and_symbol_a_terminal_shows() {
    let mut fonts = crate::fonts::snapshot();
    let wide = wide_face(&fonts, "", "");
    let mut boxes = Vec::new();
    for (name, text, columns) in SAMPLES {
        let buffer = build_buffer(&mut fonts, &run(text, *columns), "", &wide);
        let mut faces = Vec::new();
        for line in buffer.layout_runs() {
            let mut last_cluster = None;
            for glyph in line.glyphs {
                let character = &line.text[glyph.start..glyph.end];
                let face = fonts
                    .db()
                    .face(glyph.font_id)
                    .map_or_else(|| "?".to_owned(), |face| face.post_script_name.clone());
                if glyph.glyph_id == 0 && !character.trim().is_empty() {
                    boxes.push(format!("{name}: {character:?} in {face}"));
                }
                // A cluster of several glyphs is one character to read.
                if last_cluster.replace((glyph.start, glyph.end)) == Some((glyph.start, glyph.end))
                {
                    continue;
                }
                if faces.last().is_none_or(|(last, _): &(String, String)| *last != face) {
                    faces.push((face, String::new()));
                }
                faces.last_mut().expect("pushed").1.push_str(character);
            }
        }
        let faces: Vec<String> =
            faces.into_iter().map(|(face, text)| format!("{face} «{text}»")).collect();
        eprintln!("{name}: {}", faces.join(" · "));
    }
    assert!(boxes.is_empty(), "drawn as a missing glyph:\n{}", boxes.join("\n"));
}

/// The faces each character of `text` is drawn from, at `columns` a character.
fn faces(text: &str, columns: u32) -> Vec<(String, String)> {
    let mut fonts = crate::fonts::snapshot();
    let wide = wide_face(&fonts, "", "");
    let buffer = build_buffer(&mut fonts, &run(text, columns), "", &wide);
    buffer
        .layout_runs()
        .flat_map(|line| {
            line.glyphs
                .iter()
                .map(|glyph| {
                    let face = fonts
                        .db()
                        .face(glyph.font_id)
                        .map_or_else(String::new, |face| face.post_script_name.clone());
                    (line.text[glyph.start..glyph.end].to_owned(), face)
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// `⏺` is text, one column, as Terminal and Ghostty draw it; `✅` is
/// emoji, two. The terminal has already decided which by the width.
#[test]
fn a_one_column_symbol_is_text_and_a_two_column_one_is_emoji() {
    for (character, face) in faces("⏺ ⏸ ⏵ ⏹", 1) {
        if !character.trim().is_empty() {
            assert!(!crate::fallback::is_emoji_face(&face), "{character} drawn in {face}");
        }
    }
    for (character, face) in faces("✅⭐⌛⚡", 2) {
        assert!(crate::fallback::is_emoji_face(&face), "{character} drawn in {face}");
    }
}
