//! Glyphs whose outlines the platform reads for us.
//!
//! swash reads TrueType and CFF outlines. A face kept in the catalogue
//! without either — iOS's PingFang, `hvgl` only — is shaped like any other,
//! and swash draws its glyphs as nothing. Each such glyph is drawn here
//! instead: its outline asked of the platform ([`crate::system_fonts::Outlines`]),
//! filled by zeno, which swash fills with, and handed to glyphon as a custom
//! glyph where the shaper put it. A platform that reads no such face has no
//! glyph drawn here.

use std::collections::HashMap;

use glyphon::cosmic_text::Command;
use glyphon::{
    Buffer, Color, ContentType, CustomGlyph, CustomGlyphId, FontSystem,
    RasterizeCustomGlyphRequest, RasterizedCustomGlyph, fontdb,
};
use zeno::{Format, Mask, Vector};

use crate::shaping::Shaped;
use crate::system_fonts::Outlines;

/// One glyph of a piece drawn here, placed in its buffer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OutlinedGlyph {
    id: CustomGlyphId,
    /// The image's left edge, from the buffer's.
    left: f32,
    /// The glyph's line, and its baseline below that line, as glyphon
    /// places a shaped glyph: whole pixels from both.
    line_y: f32,
    baseline: f32,
    /// From the baseline up to the image's top edge, whole pixels.
    ascent: f32,
    width: f32,
    height: f32,
    color: Option<Color>,
}

impl OutlinedGlyph {
    /// The glyph as glyphon takes it, in a text area whose top is `top`.
    /// Its baseline is the one glyphon gives a shaped glyph of the same
    /// line, to the pixel, so it sits on the line beside its neighbours.
    pub(crate) fn place(&self, top: f32) -> CustomGlyph {
        let baseline = self.line_y.round() + (top + self.baseline).trunc();
        CustomGlyph {
            id: self.id,
            left: self.left,
            top: baseline - self.ascent - top,
            width: self.width,
            height: self.height,
            color: self.color,
            snap_to_physical_pixel: true,
            metadata: 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    face: fontdb::ID,
    glyph: u16,
    weight: u16,
    size: u32,
}

/// A glyph's image: its outline in the image's pixels, y down.
struct Image {
    commands: Vec<Command>,
    width: u16,
    height: u16,
}

/// Every glyph drawn here, by the custom glyph id glyphon knows it by.
/// Shared, as the font system is, by every renderer of a catalogue.
#[derive(Default)]
pub(crate) struct Outlined {
    /// Each face asked about: the platform's outlines of it, or `None`
    /// where swash draws it (or the platform cannot open it).
    faces: HashMap<fontdb::ID, Option<Outlines>>,
    ids: HashMap<Key, Option<CustomGlyphId>>,
    /// Indexed by id, with where the image sits from the glyph's origin.
    images: Vec<(Image, f32, f32)>,
    /// Every id is taken: the catalogue is to be renewed, which starts over.
    exhausted: bool,
}

impl Outlined {
    /// Whether every id is taken. A renderer that sees it renews the
    /// catalogue ([`crate::fonts::renew`]), whose shaper starts with none.
    pub(crate) fn exhausted(&self) -> bool {
        self.exhausted
    }

    /// The glyphs of `shaped` drawn here, on each of its pieces.
    pub(crate) fn attach(&mut self, fonts: &FontSystem, shaped: &mut Shaped) {
        for piece in &mut shaped.pieces {
            piece.outlined = self.glyphs(fonts, &piece.buffer);
        }
    }

    fn glyphs(&mut self, fonts: &FontSystem, buffer: &Buffer) -> Vec<OutlinedGlyph> {
        let mut found = Vec::new();
        for line in buffer.layout_runs() {
            for glyph in line.glyphs {
                if !self.draws(fonts, glyph.font_id) {
                    continue;
                }
                let key = Key {
                    face: glyph.font_id,
                    glyph: glyph.glyph_id,
                    weight: glyph.font_weight.0,
                    size: glyph.font_size.to_bits(),
                };
                let Some(id) = self.id(key) else { continue };
                let (image, left, ascent) = &self.images[usize::from(id)];
                found.push(OutlinedGlyph {
                    id,
                    left: glyph.x + glyph.x_offset * glyph.font_size + left,
                    line_y: line.line_y,
                    baseline: glyph.y - glyph.y_offset * glyph.font_size,
                    ascent: *ascent,
                    width: f32::from(image.width),
                    height: f32::from(image.height),
                    color: glyph.color_opt,
                });
            }
        }
        found
    }

    /// Whether `face` is one swash cannot draw and the platform can.
    fn draws(&mut self, fonts: &FontSystem, face: fontdb::ID) -> bool {
        self.faces
            .entry(face)
            .or_insert_with(|| {
                let info = fonts.db().face(face)?;
                let swash_draws = fonts
                    .db()
                    .with_face_data(face, |data, index| {
                        ttf_parser::RawFace::parse(data, index)
                            .is_ok_and(|raw| crate::fonts::swash_draws(&raw))
                    })
                    .unwrap_or(true);
                if swash_draws { None } else { Outlines::open(info) }
            })
            .is_some()
    }

    /// The id of `key`'s image, drawn the first time it is asked for. `None`
    /// for a glyph with nothing to draw, a space, and once every id is taken.
    fn id(&mut self, key: Key) -> Option<CustomGlyphId> {
        if let Some(id) = self.ids.get(&key) {
            return *id;
        }
        let Some(Some(outlines)) = self.faces.get_mut(&key.face) else { return None };
        let size = f32::from_bits(key.size);
        let image = outlines.outline(key.glyph, key.weight, size).and_then(image);
        let id = match image {
            Some(image) => match CustomGlyphId::try_from(self.images.len()) {
                Ok(id) => {
                    self.images.push(image);
                    Some(id)
                }
                Err(_) => {
                    self.exhausted = true;
                    return None;
                }
            },
            None => None,
        };
        self.ids.insert(key, id);
        id
    }

    /// The image glyphon asked for, filled from its outline.
    pub(crate) fn rasterize(
        &self,
        request: RasterizeCustomGlyphRequest,
    ) -> Option<RasterizedCustomGlyph> {
        let (image, ..) = self.images.get(usize::from(request.id))?;
        // Placed at whole pixels and never scaled: the request is the
        // image's own size.
        if (request.width, request.height) != (image.width, image.height) {
            return None;
        }
        let mut data = vec![0u8; usize::from(image.width) * usize::from(image.height)];
        Mask::new(&image.commands[..])
            .format(Format::Alpha)
            .size(u32::from(image.width), u32::from(image.height))
            .render_into(&mut data, None);
        Some(RasterizedCustomGlyph { data, content_type: ContentType::Mask })
    }
}

/// An outline, y up from the glyph's origin, as an image whose pixels hold
/// it, with how far its left edge and its top lie from the origin. `None`
/// when it has no ink.
fn image(outline: Vec<Command>) -> Option<(Image, f32, f32)> {
    let mut points = outline.iter().flat_map(|command| match *command {
        Command::MoveTo(p) | Command::LineTo(p) => vec![p],
        Command::QuadTo(a, b) => vec![a, b],
        Command::CurveTo(a, b, c) => vec![a, b, c],
        Command::Close => vec![],
    });
    let first = points.next()?;
    let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x, first.y);
    for point in points {
        (x0, y0, x1, y1) = (x0.min(point.x), y0.min(point.y), x1.max(point.x), y1.max(point.y));
    }
    let (left, top) = (x0.floor(), y1.ceil());
    let width = u16::try_from((x1.ceil() - left) as i64).ok()?.max(1);
    let height = u16::try_from((top - y0.floor()) as i64).ok()?.max(1);
    let flip = |p: Vector| Vector::new(p.x - left, top - p.y);
    let commands = outline
        .into_iter()
        .map(|command| match command {
            Command::MoveTo(p) => Command::MoveTo(flip(p)),
            Command::LineTo(p) => Command::LineTo(flip(p)),
            Command::QuadTo(a, b) => Command::QuadTo(flip(a), flip(b)),
            Command::CurveTo(a, b, c) => Command::CurveTo(flip(a), flip(b), flip(c)),
            Command::Close => Command::Close,
        })
        .collect();
    Some((Image { commands, width, height }, left, top))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Command> {
        vec![
            Command::MoveTo(Vector::new(x0, y0)),
            Command::LineTo(Vector::new(x1, y0)),
            Command::LineTo(Vector::new(x1, y1)),
            Command::LineTo(Vector::new(x0, y1)),
            Command::Close,
        ]
    }

    #[test]
    fn an_outline_becomes_an_image_of_whole_pixels_that_holds_it() {
        let (image, left, top) = image(square(1.5, -2.0, 9.25, 10.5)).unwrap();
        assert_eq!((left, top), (1.0, 11.0));
        assert_eq!((image.width, image.height), (9, 13));
        assert_eq!(image.commands[0], Command::MoveTo(Vector::new(0.5, 13.0)));
        assert!(super::image(Vec::new()).is_none(), "no ink, no image");
    }

    #[test]
    fn an_image_fills_its_outline() {
        let mut outlined = Outlined::default();
        outlined.images.push(image(square(0.0, 0.0, 4.0, 2.0)).unwrap());
        let request = RasterizeCustomGlyphRequest {
            id: 0,
            width: 4,
            height: 2,
            x_bin: glyphon::cosmic_text::SubpixelBin::Zero,
            y_bin: glyphon::cosmic_text::SubpixelBin::Zero,
            scale: 1.0,
        };
        let raster = outlined.rasterize(request).unwrap();
        assert_eq!(raster.content_type, ContentType::Mask);
        assert!(raster.data.iter().all(|&alpha| alpha == 255), "{:?}", raster.data);
        let wrong = RasterizeCustomGlyphRequest { width: 5, ..request };
        assert!(outlined.rasterize(wrong).is_none(), "an image is drawn at its own size");
    }

    /// A glyph drawn here sits on the pixel row glyphon gives the shaped
    /// glyphs of its line, wherever its text area's top falls.
    #[test]
    fn a_glyph_sits_on_the_baseline_glyphon_gives_its_line() {
        let glyph = OutlinedGlyph {
            id: 0,
            left: 3.0,
            line_y: 12.6,
            baseline: 0.0,
            ascent: 10.0,
            width: 12.0,
            height: 13.0,
            color: None,
        };
        for top in [0.0f32, 20.25, 20.75, -0.4] {
            let placed = glyph.place(top);
            let shaped_baseline = (glyph.line_y).round() + (top + glyph.baseline).trunc();
            assert_eq!(top + placed.top + glyph.ascent, shaped_baseline, "top {top}");
            assert_eq!((placed.top + top).fract(), 0.0, "whole pixels at {top}");
        }
    }
}
