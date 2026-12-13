//! The terminal's glyphs, shaped a row at a time and prepared a few rows at
//! a time.
//!
//! glyphon prepares a text renderer by walking every glyph it is handed. A
//! screen is thousands of glyphs, and a frame of output usually changes a
//! few rows of them. So each row keeps the runs it shaped, and every
//! [`ROWS_PER_GROUP`] rows share a renderer: a row the layout did not lay out
//! again ([`TextBand::changed`]) is not shaped, and a group none of whose
//! rows changed keeps the vertices it prepared. A renderer is a draw call
//! with its own state, which the encoder checks; one a row made those cost
//! more than the glyphs they saved.
//!
//! The atlas lets a glyph go only once a trim says no group uses it. A frame
//! that prepares some groups cannot say that of the rest, so it does not
//! trim; a frame that prepares them all does — when every row changed, when
//! the atlas is full, and every [`TRIM_EVERY`] frames at the latest. A glyph
//! kept until then keeps its place: growing the atlas moves none, and the
//! vertices name their glyphs in pixels.

use std::collections::HashMap;
use std::ops::Range;

use glyphon::{CustomGlyph, PrepareError, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport};

use crate::draw::TextRun;
use crate::fonts::Shaping;
use crate::layout::TextBand;
use crate::shaping::{Shaped, glyph_color};

/// How many frames may prepare only the groups that changed before every
/// group is prepared again and the atlas lets go of glyphs none draws: two
/// seconds of output at 60 frames a second.
const TRIM_EVERY: u32 = 120;

/// How many shaping frames, of any renderer, a word stays in the shared word
/// cache without being shaped again: a minute of a program redrawing every
/// frame. A row that does not change is never shaped, so a word in it ages.
const KEPT_WORDS: u64 = 3600;

/// Rows per renderer: a spinner's row prepares this many rows' glyphs, and
/// a screen of 60 rows is eight draws rather than sixty.
const ROWS_PER_GROUP: usize = 8;

/// What a frame of text is prepared with.
pub(crate) struct Gpu<'a> {
    pub(crate) device: &'a wgpu::Device,
    pub(crate) queue: &'a wgpu::Queue,
    pub(crate) atlas: &'a mut TextAtlas,
    pub(crate) viewport: &'a Viewport,
}

/// The families a run is shaped in: the grid's, and its wide one.
pub(crate) struct Faces<'a> {
    pub(crate) primary: &'a str,
    pub(crate) wide: &'a str,
}

/// Every row's text as last shaped, and every group's glyphs as last
/// prepared.
#[derive(Default)]
pub(crate) struct TextRows {
    /// Each row's runs, shaped.
    rows: Vec<Vec<(BufferKey, Shaped)>>,
    /// The glyphs of rows `ROWS_PER_GROUP * i ..`, for each `i`.
    groups: Vec<TextRenderer>,
    /// Frames since every group was prepared and the atlas trimmed.
    untrimmed: u32,
}

impl TextRows {
    /// Lets go of every row: the next frame shapes and prepares them all.
    /// For a change of fonts, or of the atlas the rows were prepared in.
    pub(crate) fn forget(&mut self) {
        self.rows.clear();
        self.groups.clear();
    }

    /// Shapes the rows of `runs` that changed and prepares their groups.
    /// `bands` are the layout's rows; `None`, or bands that do not cover
    /// `runs` in order, make every run one row that changed.
    pub(crate) fn prepare(
        &mut self,
        gpu: &mut Gpu<'_>,
        shaping: &mut Shaping,
        runs: &[TextRun],
        bands: Option<&[TextBand]>,
        faces: &Faces<'_>,
    ) -> Result<(), PrepareError> {
        let whole;
        let bands = match bands.filter(|bands| covers(bands, runs.len())) {
            Some(bands) => bands,
            None => {
                whole = [TextBand { texts: 0..runs.len(), changed: true }];
                &whole
            }
        };
        let full = bands.len() != self.rows.len()
            || self.untrimmed >= TRIM_EVERY
            || bands.iter().all(|band| band.changed);
        self.shape(shaping, runs, bands, full, faces);
        if shaping.outlined.exhausted() {
            // Every outlined glyph id is taken: the next measure takes a new
            // shaper, which has them all to give again.
            crate::fonts::renew();
        }
        if full {
            gpu.atlas.trim();
            self.untrimmed = 0;
        } else {
            self.untrimmed += 1;
        }
        let prepared = match self.prepare_glyphs(gpu, shaping, runs, bands, full) {
            // Glyphs of groups not prepared this frame filled it: let go of
            // what none draws, which only preparing them all can tell.
            Err(PrepareError::AtlasFull) if !full => {
                gpu.atlas.trim();
                self.untrimmed = 0;
                self.prepare_glyphs(gpu, shaping, runs, bands, true)
            }
            prepared => prepared,
        };
        // A group left half prepared is not one to keep: the next frame
        // prepares them all.
        if prepared.is_err() {
            self.forget();
        }
        prepared
    }

    /// Every group's glyphs, top to bottom.
    pub(crate) fn render(
        &self,
        atlas: &TextAtlas,
        viewport: &Viewport,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<(), glyphon::RenderError> {
        for group in &self.groups {
            group.render(atlas, viewport, pass)?;
        }
        Ok(())
    }

    /// Shapes the runs of the rows that changed. A row's old buffers are
    /// offered to the new runs by what they were shaped from, so text that
    /// only moved — a scroll — is not shaped again.
    fn shape(
        &mut self,
        shaping: &mut Shaping,
        runs: &[TextRun],
        bands: &[TextBand],
        full: bool,
        faces: &Faces<'_>,
    ) {
        let mut spare: HashMap<BufferKey, Vec<Shaped>> = HashMap::new();
        for (index, row) in self.rows.iter_mut().enumerate() {
            if full || bands.get(index).is_none_or(|band| band.changed) {
                for (key, shaped) in row.drain(..) {
                    spare.entry(key).or_default().push(shaped);
                }
            }
        }
        self.rows.resize_with(bands.len(), Vec::new);
        let mut shaped_any = false;
        for (band, row) in bands.iter().zip(&mut self.rows) {
            if !(full || band.changed) {
                continue;
            }
            *row = runs[band.texts.clone()]
                .iter()
                .map(|run| {
                    let key = BufferKey::of(run);
                    let shaped = spare.get_mut(&key).and_then(Vec::pop).unwrap_or_else(|| {
                        shaped_any = true;
                        let mut shaped = crate::shaping::shape(
                            &mut shaping.fonts,
                            run,
                            faces.primary,
                            faces.wide,
                        );
                        shaping.outlined.attach(&shaping.fonts, &mut shaped);
                        shaped
                    });
                    (key, shaped)
                })
                .collect();
        }
        if shaped_any {
            shaping.fonts.shape_run_cache.trim(KEPT_WORDS);
        }
    }

    /// Prepares each group with a row that changed — every group when `full`.
    fn prepare_glyphs(
        &mut self,
        gpu: &mut Gpu<'_>,
        shaping: &mut Shaping,
        runs: &[TextRun],
        bands: &[TextBand],
        full: bool,
    ) -> Result<(), PrepareError> {
        let count = bands.len().div_ceil(ROWS_PER_GROUP);
        self.groups.truncate(count);
        while self.groups.len() < count {
            let group =
                TextRenderer::new(gpu.atlas, gpu.device, wgpu::MultisampleState::default(), None);
            self.groups.push(group);
        }
        for (index, group) in self.groups.iter_mut().enumerate() {
            let rows = group_rows(index, bands.len());
            let bands = &bands[rows.clone()];
            if !(full || bands.iter().any(|band| band.changed)) {
                continue;
            }
            let rows = bands
                .iter()
                .zip(&self.rows[rows])
                .map(|(band, shaped)| (&runs[band.texts.clone()], shaped.as_slice()));
            let outlined: Vec<Vec<Vec<CustomGlyph>>> =
                rows.clone().map(|(runs, shaped)| outlined_glyphs(runs, shaped)).collect();
            let areas = rows
                .zip(&outlined)
                .flat_map(|((runs, shaped), outlined)| text_areas(runs, shaped, outlined));
            let Shaping { fonts, swash, outlined } = shaping;
            group.prepare_with_custom(
                gpu.device,
                gpu.queue,
                fonts,
                gpu.atlas,
                gpu.viewport,
                areas,
                swash,
                |request| outlined.rasterize(request),
            )?;
        }
        Ok(())
    }
}

/// The rows group `index` draws, of `rows`.
fn group_rows(index: usize, rows: usize) -> Range<usize> {
    let start = (index * ROWS_PER_GROUP).min(rows);
    start..(start + ROWS_PER_GROUP).min(rows)
}

/// Bands that name every run once, in order.
fn covers(bands: &[TextBand], runs: usize) -> bool {
    let mut next = 0;
    for band in bands {
        if band.texts.start != next || band.texts.end < band.texts.start {
            return false;
        }
        next = band.texts.end;
    }
    next == runs
}

/// Where a piece's buffer is placed down the row: its first line's
/// baseline on the piece's.
fn area_top(run: &TextRun, piece: &crate::shaping::Piece) -> f32 {
    let line_y = piece.buffer.layout_runs().next().map_or(0.0, |line| line.line_y);
    run.y + piece.baseline.unwrap_or(run.baseline) - line_y
}

/// Each piece's glyphs the platform outlines, placed in its text area, in
/// the order [`text_areas`] takes the pieces.
fn outlined_glyphs(runs: &[TextRun], shaped: &[(BufferKey, Shaped)]) -> Vec<Vec<CustomGlyph>> {
    runs.iter()
        .zip(shaped)
        .flat_map(|(run, (_, shaped))| {
            shaped.pieces.iter().map(move |piece| {
                let top = area_top(run, piece);
                piece.outlined.iter().map(|glyph| glyph.place(top)).collect()
            })
        })
        .collect()
}

/// Each run's buffers, placed by `left`/`top`, with the glyphs of each piece
/// the platform outlines (`outlined`, one list a piece).
fn text_areas<'a>(
    runs: &[TextRun],
    shaped: &'a [(BufferKey, Shaped)],
    outlined: &'a [Vec<CustomGlyph>],
) -> Vec<TextArea<'a>> {
    let mut areas = Vec::with_capacity(runs.len());
    let mut outlined = outlined.iter();
    for (run, (_, shaped)) in runs.iter().zip(shaped) {
        // The row's box, and a cell either side: a glyph is placed on its
        // own cell, and an italic's overhang or a tall mark is the row's to
        // clip, not the run's.
        let bounds = TextBounds {
            left: (run.x - run.cell_width).floor() as i32,
            top: run.y.floor() as i32,
            right: (run.x + run.width + run.cell_width).ceil() as i32,
            bottom: (run.y + run.height).ceil() as i32,
        };
        let strikes: &[f32] = if shaped.embolden > 0.0 { &[0.0, shaped.embolden] } else { &[0.0] };
        for piece in &shaped.pieces {
            let top = area_top(run, piece);
            let custom_glyphs = outlined.next().map_or(&[][..], Vec::as_slice);
            for strike in strikes {
                areas.push(TextArea {
                    buffer: &piece.buffer,
                    left: run.x + piece.left + strike,
                    top,
                    scale: 1.0,
                    bounds,
                    default_color: glyph_color(run.color),
                    custom_glyphs,
                });
            }
        }
    }
    areas
}

/// The parts of a run that decide how it is shaped. Position does not: the
/// same buffer is placed at a new `left`/`top` when a row only scrolls.
#[derive(PartialEq, Eq, Hash)]
struct BufferKey {
    font_size: u32,
    cell_width: u32,
    text: String,
    columns: u32,
    boundaries: Vec<u32>,
    baseline: u32,
    height: u32,
    color: [u8; 4],
    bold: bool,
    italic: bool,
}

impl BufferKey {
    fn of(run: &TextRun) -> Self {
        Self {
            font_size: run.font_size.to_bits(),
            cell_width: run.cell_width.to_bits(),
            text: run.text.clone(),
            columns: run.columns,
            boundaries: run.boundaries.clone(),
            baseline: run.baseline.to_bits(),
            height: run.height.to_bits(),
            color: run.color.to_bytes(),
            bold: run.bold,
            italic: run.italic,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band(texts: Range<usize>) -> TextBand {
        TextBand { texts, changed: false }
    }

    #[test]
    fn bands_must_name_every_run_once_in_order() {
        assert!(covers(&[], 0));
        assert!(covers(&[band(0..2), band(2..2), band(2..5)], 5));
        assert!(!covers(&[band(0..2), band(2..4)], 5), "a run left out");
        assert!(!covers(&[band(0..2), band(1..5)], 5), "a run named twice");
        assert!(!covers(&[band(2..5), band(0..2)], 5), "out of order");
        assert!(!covers(&[], 1));
    }

    #[test]
    fn groups_take_rows_in_eights_and_the_last_takes_the_rest() {
        assert_eq!(group_rows(0, 20), 0..8);
        assert_eq!(group_rows(2, 20), 16..20);
        assert_eq!(group_rows(0, 3), 0..3);
        assert_eq!(20usize.div_ceil(ROWS_PER_GROUP), 3);
    }
}
