//! A run shaped, and each of its glyphs placed on the cell it belongs to.
//!
//! The shaper lays glyphs end to end by their advances. A terminal does not:
//! a cell's glyph starts at the cell, whatever the glyph before it measured.
//! Spaced to the column pitch (`Buffer::set_monospace_width`), the primary
//! face's advances already are the cells; a fallback glyph's are not. A Nerd
//! Font icon is an em wide where the cell is six tenths of one, and rounded
//! to the pitch it takes two columns and pushes the rest of its run one to
//! the right. So a run is shaped whole, and checked: every cluster where its
//! cells begin, as wide as they are, and inside the row. A run that passes
//! is drawn as shaped. One that does not is drawn in pieces — the stretches
//! that fit, shaped on their own at their first cell, and each cluster that
//! does not, alone, scaled down to its cells and centred in them — as
//! Ghostty, kitty and WezTerm constrain a glyph to its cell.
//!
//! The cells are the terminal's ([`crate::Run::boundaries`]), never graphemes
//! found again: a flag is two cells, and `नमस्ते` four. A stretch is also
//! broken where its clusters stop following on from each other: Hebrew and
//! Arabic come back from the shaper right to left, and a terminal shows its
//! cells in the order they were written, so each such cell is its own piece.

use std::ops::Range;

use glyphon::{
    Attrs, Buffer, Color, Family, FontSystem, LayoutGlyph, Metrics, Shaping, Style, Weight, fontdb,
};

use crate::draw::{Rgba, TextRun};
use crate::fonts::{covers, face_id};

/// One buffer of a run and where it goes.
pub(crate) struct Piece {
    pub(crate) buffer: Buffer,
    /// Where the buffer's text begins in the run's.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) start: usize,
    /// From the run's left edge to the buffer's.
    pub(crate) left: f32,
    /// From the row's top to this buffer's baseline; `None` is the row's
    /// own ([`TextRun::baseline`]).
    pub(crate) baseline: Option<f32>,
    /// Its glyphs the platform outlines, which swash draws as nothing
    /// ([`crate::outlined`]); filled once the run is shaped.
    pub(crate) outlined: Vec<crate::outlined::OutlinedGlyph>,
}

impl Piece {
    fn new(buffer: Buffer, start: usize, left: f32, baseline: Option<f32>) -> Self {
        Self { buffer, start, left, baseline, outlined: Vec::new() }
    }
}

/// A run shaped and placed, cell by cell.
pub(crate) struct Shaped {
    pub(crate) pieces: Vec<Piece>,
    /// How far right a bold run is drawn a second time, in pixels, when its
    /// family has no bold face to draw it in; 0 when it has one.
    pub(crate) embolden: f32,
}

/// How far a cluster may sit from its cell, or differ from its width, and
/// still be drawn as shaped: half a pixel, the rounding of a position.
const SLACK: f32 = 0.5;

pub(crate) fn family(name: &str) -> Family<'_> {
    if name.is_empty() { Family::Monospace } else { Family::Name(name) }
}

pub(crate) fn glyph_color(color: Rgba) -> Color {
    let [r, g, b, a] = color.to_bytes();
    Color::rgba(r, g, b, a)
}

/// The weight to ask of a named family. cosmic-text keeps a named face only
/// when its weight matches exactly (or its `wght` axis covers the request);
/// any other weight falls through to whatever face has it. So the weight of
/// the face CSS would pick in that family is asked for: its bold where it has
/// one, PingFang's semibold, and the one face a stored face id names.
pub(crate) fn requested_weight(fonts: &FontSystem, name: &str, bold: bool) -> Weight {
    let css = if bold { Weight::BOLD } else { Weight::NORMAL };
    if name.is_empty() {
        return css;
    }
    let query =
        fontdb::Query { families: &[Family::Name(name)], weight: css, ..Default::default() };
    let Some(face) = fonts.db().query(&query).and_then(|id| fonts.db().face(id)) else {
        return css;
    };
    if variable_covers(fonts.db(), face.id, css.0) { css } else { face.weight }
}

fn variable_covers(db: &fontdb::Database, id: fontdb::ID, weight: u16) -> bool {
    db.with_face_data(id, |data, index| {
        let Ok(font) = ttf_parser::Face::parse(data, index) else {
            return false;
        };
        let tag = ttf_parser::Tag::from_bytes(b"wght");
        let weight = f32::from(weight);
        font.variation_axes()
            .into_iter()
            .any(|axis| axis.tag == tag && axis.min_value <= weight && weight <= axis.max_value)
    })
    .unwrap_or(false)
}

pub(crate) fn face_matches(fonts: &FontSystem, id: fontdb::ID, name: &str) -> bool {
    fonts.db().face(id).is_some_and(|face| face.families.iter().any(|(family, _)| family == name))
}

/// The family double-width text is drawn in: the chosen one, the primary when
/// it has such glyphs, or the platform's for the reader's language. Always
/// one family where there is one — left to fallback, every character is
/// looked for on its own, and a line of Chinese comes out in a Japanese face
/// with the odd Songti glyph.
pub(crate) fn wide_face(fonts: &FontSystem, primary: &str, wide: &str) -> String {
    if !wide.is_empty() {
        return wide.to_owned();
    }
    default_wide_face(fonts, primary).unwrap_or(primary).to_owned()
}

pub(crate) fn default_wide_face<'a>(fonts: &FontSystem, primary: &'a str) -> Option<&'a str> {
    if !primary.is_empty() && covers(fonts.db(), primary, WIDE_SAMPLE) {
        return Some(primary);
    }
    crate::system_fonts::wide_families()
        .iter()
        .map(String::as_str)
        .find(|family| covers(fonts.db(), family, WIDE_SAMPLE))
}

/// What a double-width cell is measured from.
pub(crate) const WIDE_SAMPLE: char = '中';

/// One run, shaped and placed on its cells. `wide` is the family
/// double-width runs are drawn in ([`wide_face`]).
pub(crate) fn shape(fonts: &mut FontSystem, run: &TextRun, primary: &str, wide: &str) -> Shaped {
    let cells: Vec<Range<usize>> = crate::frame::cells(&run.text, &run.boundaries).collect();
    let pitch = run.cell_width * run.columns.max(1) as f32 / cells.len().max(1) as f32;
    let chosen = if pitch > run.cell_width * 1.5 && !wide.is_empty() { wide } else { primary };
    let shaper = Shaper { run, chosen, wide: chosen != primary, pitch };
    let embolden = if run.bold && requested_weight(fonts, chosen, true).0 < 600 {
        (run.font_size / 24.0).round().max(1.0)
    } else {
        0.0
    };
    if cells.is_empty() {
        return Shaped { pieces: Vec::new(), embolden };
    }

    let whole = shaper.buffer(fonts, &run.text, Some(pitch), run.font_size);
    let clusters = clusters(fonts, &whole, &cells, &shaper);
    if clusters.iter().all(|cluster| cluster.fits && cluster.offset.abs() <= SLACK) {
        let piece = Piece::new(whole, 0, 0.0, None);
        return Shaped { pieces: vec![piece], embolden };
    }

    // Stretches of cells whose clusters fit and follow on from each other,
    // as `(cells, offset)`, and the clusters that fit no cells, alone.
    let mut pieces = Vec::new();
    let mut fitting: Option<(Range<usize>, f32)> = None;
    let flush = |fonts: &mut FontSystem,
                 pieces: &mut Vec<Piece>,
                 fitting: &mut Option<(Range<usize>, f32)>| {
        if let Some((span, _)) = fitting.take() {
            let start = cells[span.start].start;
            let text = &run.text[start..cells[span.end - 1].end];
            let buffer = shaper.buffer(fonts, text, Some(pitch), run.font_size);
            let left = span.start as f32 * pitch;
            pieces.push(Piece::new(buffer, start, left, None));
        }
    };
    let mut next = 0;
    for cluster in &clusters {
        if cluster.fits {
            let follows = fitting.as_ref().is_some_and(|(span, offset)| {
                span.end == cluster.cells.start && (cluster.offset - offset).abs() <= SLACK
            });
            if !follows {
                flush(fonts, &mut pieces, &mut fitting);
            }
            // A cell no glyph came from (a lone joiner) goes with the stretch.
            let start = if follows { cluster.cells.start } else { next.min(cluster.cells.start) };
            let span = &mut fitting.get_or_insert((start..start, cluster.offset)).0;
            span.end = cluster.cells.end;
        } else {
            flush(fonts, &mut pieces, &mut fitting);
            let start = cells[cluster.cells.start].start;
            let text = &run.text[start..cells[cluster.cells.end - 1].end];
            pieces.push(shaper.alone(fonts, text, start, cluster.cells.clone()));
        }
        next = next.max(cluster.cells.end);
    }
    flush(fonts, &mut pieces, &mut fitting);
    Shaped { pieces, embolden }
}

/// The glyphs of one cluster, against the cells it covers.
struct Cluster {
    /// The cells, by index.
    cells: Range<usize>,
    /// As wide as its cells, and inside the row.
    fits: bool,
    /// How far it was shaped from where its first cell begins.
    offset: f32,
}

/// Each cluster of `buffer`, in the order of its cells, judged against them.
fn clusters(
    fonts: &mut FontSystem,
    buffer: &Buffer,
    cells: &[Range<usize>],
    shaper: &Shaper<'_>,
) -> Vec<Cluster> {
    let cell_of = |byte: usize| cells.partition_point(|cell| cell.start <= byte).saturating_sub(1);
    let mut glyphs: Vec<(Range<usize>, f32, f32, bool)> = Vec::new();
    for line in buffer.layout_runs() {
        for glyph in line.glyphs {
            let (start, end) = (glyph.start, glyph.end);
            let first = cell_of(start);
            let span = first..cell_of(end.saturating_sub(1).max(start)).max(first) + 1;
            let tall = is_emoji(fonts, glyph.font_id)
                && face_box(fonts, glyph)
                    .is_some_and(|(above, below)| above + below > shaper.run.height + SLACK);
            glyphs.push((span, glyph.x, glyph.w, tall));
        }
    }
    // Glyphs come in the order they are seen, and a line that begins right
    // to left is seen from its end. In the cells' order, glyphs whose cells
    // overlap are one cluster: a cell is drawn whole or not at all.
    glyphs.sort_by_key(|(span, ..)| span.start);
    let mut found: Vec<(Range<usize>, f32, f32, bool)> = Vec::new();
    for (span, x, advance, tall) in glyphs {
        match found.last_mut() {
            Some((cells, left, width, too_tall)) if span.start < cells.end => {
                cells.end = cells.end.max(span.end);
                *left = left.min(x);
                *width += advance;
                *too_tall |= tall;
            }
            _ => found.push((span, x, advance, tall)),
        }
    }
    found
        .into_iter()
        .map(|(cells, x, advance, tall)| {
            let width = cells.len() as f32 * shaper.pitch;
            Cluster {
                fits: (advance - width).abs() <= SLACK && !tall,
                offset: x - cells.start as f32 * shaper.pitch,
                cells,
            }
        })
        .collect()
}

struct Shaper<'a> {
    run: &'a TextRun,
    /// The family the run is drawn in.
    chosen: &'a str,
    /// Whether that is the wide family rather than the primary.
    wide: bool,
    /// The width of one cell of the run.
    pitch: f32,
}

impl Shaper<'_> {
    /// `text` in one buffer: spaced to `pitch` when given, at its own
    /// advances when not.
    fn buffer(
        &self,
        fonts: &mut FontSystem,
        text: &str,
        pitch: Option<f32>,
        font_size: f32,
    ) -> Buffer {
        let run = self.run;
        let mut buffer = Buffer::new(fonts, Metrics::new(font_size, run.height));
        if let Some(pitch) = pitch {
            // cosmic-text 0.19 rounds each pixel advance to a multiple of
            // `width / font_size`. Passing the pixel pitch would snap to a
            // fraction of a pixel; multiplied back by the size, the snap
            // grid is one column.
            buffer.set_monospace_width(Some(pitch * font_size));
        }
        // A tab in a cell is one column: the cursor jump already left blank
        // cells after it, and cosmic-text's default stop is eight columns.
        buffer.set_tab_width(1);

        let mut attrs = Attrs::new()
            .family(family(self.chosen))
            .weight(requested_weight(fonts, self.chosen, run.bold))
            .color(glyph_color(run.color));
        if run.italic {
            attrs = attrs.style(Style::Italic);
        }
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);
        let symbols = redirects(fonts, &buffer, self.chosen, self.wide, run.bold);
        if !symbols.is_empty() {
            let mut spans = Vec::new();
            let mut at = 0;
            for (range, symbol) in &symbols {
                spans.push((&text[at..range.start], attrs.clone()));
                spans.push((&text[range.clone()], attrs.clone().family(family(symbol))));
                at = range.end;
            }
            spans.push((&text[at..], attrs.clone()));
            buffer.set_rich_text(spans, &attrs, Shaping::Advanced, None);
            buffer.shape_until_scroll(fonts, false);
        }
        buffer
    }

    /// A cluster that does not fit its cells, drawn alone: at its own
    /// advance, scaled down until it fits across and down, and centred in
    /// its cells. One that fits unscaled keeps the row's baseline.
    fn alone(
        &self,
        fonts: &mut FontSystem,
        text: &str,
        start: usize,
        cells: Range<usize>,
    ) -> Piece {
        let run = self.run;
        let buffer = self.buffer(fonts, text, None, run.font_size);
        let room = cells.len() as f32 * self.pitch;
        let (advance, above, below) = extent(fonts, &buffer);
        let mut scale = 1.0f32;
        if advance > room + SLACK {
            scale = scale.min(room / advance);
        }
        if above + below > run.height {
            scale = scale.min(run.height / (above + below));
        }
        let outside = above > run.baseline || run.baseline + below > run.height;
        let buffer = if scale < 1.0 {
            self.buffer(fonts, text, None, run.font_size * scale)
        } else {
            buffer
        };
        let left = cells.start as f32 * self.pitch + ((room - advance * scale) / 2.0).max(0.0);
        let baseline = (scale < 1.0 || outside)
            .then(|| (run.height - (above + below) * scale) / 2.0 + above * scale);
        Piece::new(buffer, start, left, baseline)
    }
}

/// A buffer's advance, and how far its ink reaches above and below the
/// baseline: an emoji face's whole box, any other glyph's outline.
fn extent(fonts: &mut FontSystem, buffer: &Buffer) -> (f32, f32, f32) {
    let (mut advance, mut above, mut below) = (0.0f32, 0.0f32, 0.0f32);
    for line in buffer.layout_runs() {
        advance = advance.max(line.line_w);
        for glyph in line.glyphs {
            let reach = if is_emoji(fonts, glyph.font_id) {
                face_box(fonts, glyph)
            } else {
                glyph_box(fonts, glyph)
            };
            if let Some((up, down)) = reach {
                above = above.max(up - glyph.y_offset * glyph.font_size);
                below = below.max(down + glyph.y_offset * glyph.font_size);
            }
        }
    }
    (advance, above, below)
}

/// A face's ascent and descent at the glyph's size, in pixels.
fn face_box(fonts: &FontSystem, glyph: &LayoutGlyph) -> Option<(f32, f32)> {
    fonts.db().with_face_data(glyph.font_id, |data, index| {
        let face = ttf_parser::Face::parse(data, index).ok()?;
        let scale = glyph.font_size / f32::from(face.units_per_em());
        Some((f32::from(face.ascender()) * scale, -f32::from(face.descender()) * scale))
    })?
}

/// A glyph's outline above and below the baseline at its size, in pixels.
fn glyph_box(fonts: &FontSystem, glyph: &LayoutGlyph) -> Option<(f32, f32)> {
    fonts.db().with_face_data(glyph.font_id, |data, index| {
        let face = ttf_parser::Face::parse(data, index).ok()?;
        let scale = glyph.font_size / f32::from(face.units_per_em());
        let bounds = face.glyph_bounding_box(ttf_parser::GlyphId(glyph.glyph_id))?;
        Some((f32::from(bounds.y_max) * scale, -f32::from(bounds.y_min) * scale))
    })?
}

/// Characters that choose how the one before them looks rather than being
/// drawn: a face need not carry them to draw the cluster.
fn is_selector(character: char) -> bool {
    matches!(character, '\u{FE0E}' | '\u{FE0F}' | '\u{200D}')
}

/// The clusters of a run that fallback drew from the wrong face, and the face
/// to draw each in. A cluster no listed face carries keeps the one it had.
/// The terminal has already said text or emoji, by the width it gave; a
/// variation selector says it again, and wins.
///
/// - Colour emoji in one column, or asking for text (`U+FE0E`): text
///   ([`crate::system_fonts::TEXT_SYMBOL_FAMILIES`]), unless the cluster asks
///   for emoji (`U+FE0F`).
/// - Text from a face other than the wide one, in two columns: emoji
///   ([`crate::system_fonts::EMOJI_FAMILIES`]), unless it asks for text.
/// - An icon of the private use area from anywhere but the run's own face: a
///   system font's private codes are its own (Wingdings' symbols sit on
///   Font Awesome's), and a prompt's icons are Nerd Fonts'
///   ([`crate::fonts::SYMBOLS_FAMILY`]). A patched font chosen for the run
///   draws its own.
fn redirects(
    fonts: &mut FontSystem,
    buffer: &Buffer,
    chosen: &str,
    wide: bool,
    bold: bool,
) -> Vec<(Range<usize>, &'static str)> {
    let own = if chosen.is_empty() {
        fonts.db().family_name(&Family::Monospace).to_owned()
    } else {
        chosen.to_owned()
    };
    let mut found = Vec::new();
    for line in buffer.layout_runs() {
        for glyph in line.glyphs {
            let cluster = &line.text[glyph.start..glyph.end];
            if found.iter().any(|(r, _)| r == &(glyph.start..glyph.end))
                || cluster.chars().all(is_selector)
            {
                continue;
            }
            let emoji = is_emoji(fonts, glyph.font_id);
            let text = cluster.contains('\u{FE0E}');
            let families: &[&'static str] = if cluster.chars().all(is_private_use)
                && !wide
                && (glyph.glyph_id == 0 || !face_matches(fonts, glyph.font_id, &own))
                && !face_matches(fonts, glyph.font_id, crate::fonts::SYMBOLS_FAMILY)
            {
                &[crate::fonts::SYMBOLS_FAMILY]
            } else if emoji && (text || (!wide && !cluster.contains('\u{FE0F}'))) {
                crate::system_fonts::TEXT_SYMBOL_FAMILIES
            } else if wide && !emoji && !text && !face_matches(fonts, glyph.font_id, &own) {
                crate::system_fonts::EMOJI_FAMILIES
            } else {
                continue;
            };
            let carrier = families.iter().copied().find(|family| {
                face_id(fonts.db(), family).is_some_and(|id| {
                    let weight = requested_weight(fonts, family, bold);
                    fonts.get_font(id, weight).is_some_and(|font| {
                        let map = font.as_swash().charmap();
                        cluster
                            .chars()
                            .filter(|character| !is_selector(*character))
                            .all(|character| map.map(character) != 0)
                    })
                })
            });
            if let Some(carrier) = carrier {
                found.push((glyph.start..glyph.end, carrier));
            }
        }
    }
    found.sort_by_key(|(range, _)| range.start);
    found
}

fn is_emoji(fonts: &FontSystem, id: fontdb::ID) -> bool {
    fonts
        .db()
        .face(id)
        .is_some_and(|face| crate::system_fonts::is_emoji_face(&face.post_script_name))
}

/// Codes Unicode leaves to fonts to agree on: the BMP's and planes 15 and 16.
fn is_private_use(character: char) -> bool {
    matches!(character, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{10FFFD}')
}

#[cfg(test)]
pub(crate) mod tests;
