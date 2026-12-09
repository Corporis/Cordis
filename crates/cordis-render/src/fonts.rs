//! One font catalogue for native hosts. Storage and native font discovery belong
//! to the host; parsing, face identity and shaping belong to this crate.
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use glyphon::{FontSystem, SwashCache, fontdb};
use sha2::{Digest, Sha256};

const ALIAS_LANGUAGE: fontdb::Language = fontdb::Language::English_UnitedStates;

use crate::RenderError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontFace {
    /// Imported faces use content SHA256 + collection index, never a filename.
    pub id: String,
    pub family: String,
    pub name: String,
}

struct Catalogue {
    db: fontdb::Database,
    faces: Vec<FontFace>,
    generation: u64,
    /// What every renderer of this generation shapes with, made when the
    /// first one asks.
    shaper: Option<Shaper>,
}

/// The font system and glyph rasterizer every renderer draws with.
///
/// cosmic-text caches inside a `FontSystem`: each face it has read, which
/// faces answer a family, which carry a character. Building the answers
/// reads font files from disk. A renderer with its own system paid that on
/// its first frame, so a tab shown for the first time stalled the window
/// while it looked for the fallback face of a `❯` another tab had already
/// found. Shared, a face is read once for the process.
#[derive(Clone)]
pub(crate) struct Shaper(Arc<Mutex<Shaping>>);

pub(crate) struct Shaping {
    pub(crate) fonts: FontSystem,
    /// Rasterized glyphs, keyed by face ids of `fonts`.
    pub(crate) swash: SwashCache,
}

impl Shaper {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Shaping> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

fn lock_catalogue() -> std::sync::MutexGuard<'static, Catalogue> {
    catalogue().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Symbols Nerd Font Mono 3.5.1 (`fonts/`, MIT; its icon sets' own licences
/// beside it). The icons prompts, editors and file listers print — a git
/// branch, a folder, a language's logo — sit in the private use area, where
/// no system font draws them: shipped with the renderer, as Ghostty and
/// WezTerm ship it, they are drawn without a patched font installed.
const SYMBOLS: &[u8] = include_bytes!("../fonts/SymbolsNerdFontMono-Regular.ttf");

/// The bundled face's family ([`SYMBOLS`]).
pub(crate) const SYMBOLS_FAMILY: &str = "Symbols Nerd Font Mono";

const MAX_FONT_BYTES: u64 = 128 * 1024 * 1024;

fn catalogue() -> &'static Mutex<Catalogue> {
    static CATALOGUE: OnceLock<Mutex<Catalogue>> = OnceLock::new();
    CATALOGUE.get_or_init(|| {
        #[allow(unused_mut)]
        let mut db = fontdb::Database::new();
        // fontdb 0.23 otherwise attempts Linux font directories on iOS.
        #[cfg(not(target_os = "ios"))]
        db.load_system_fonts();
        #[cfg(target_os = "ios")]
        crate::ios_fonts::load(&mut db);
        // The system's faces as well as imported ones: an iPhone's PingFang
        // has no outline this renderer draws, and kept it would be chosen.
        drop_undrawable_faces(&mut db);
        normalize_monospace_metadata(&mut db);
        #[cfg(target_os = "macos")]
        db.set_monospace_family("Menlo");
        #[cfg(target_os = "ios")]
        db.set_monospace_family(crate::ios_fonts::MONOSPACE);
        #[cfg(windows)]
        if let Some(family) = windows_monospace(&db) {
            db.set_monospace_family(family);
        }
        // A stored face id has to be a family query. PostScript names are not
        // families until they are installed beside the public family.
        install_identity_aliases(&mut db);
        let faces = published_faces(&db);
        // After the faces a person picks from: this one is only looked in.
        db.load_font_source(fontdb::Source::Binary(Arc::new(SYMBOLS)));
        Mutex::new(Catalogue { db, faces, generation: 0, shaper: None })
    })
}

pub fn font_faces() -> Vec<FontFace> {
    let mut faces = lock_catalogue().faces.clone();
    faces.sort_by(|a, b| (&a.family, &a.name, &a.id).cmp(&(&b.family, &b.name, &b.id)));
    faces.dedup_by(|a, b| a.id == b.id);
    faces
}

const UNDRAWABLE: &str = "font has no TrueType, CFF or bitmap glyphs to draw";

/// Validate before publishing anything to the live catalogue.
pub fn register_font(data: Vec<u8>) -> Result<Vec<FontFace>, RenderError> {
    if data.is_empty() || data.len() as u64 > MAX_FONT_BYTES {
        return Err(RenderError::Font("font must contain between 1 byte and 128 MiB".into()));
    }
    let digest = content_digest(&data);
    let mut parsed = fontdb::Database::new();
    let ids = parsed.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(data)));
    if ids.is_empty() {
        return Err(RenderError::Font("not a supported TTF, OTF or TTC font".into()));
    }
    drop_undrawable_faces(&mut parsed);
    if parsed.is_empty() {
        return Err(RenderError::Font(UNDRAWABLE.into()));
    }
    normalize_monospace_metadata(&mut parsed);
    let ids = parsed.faces().map(|face| face.id).collect::<Vec<_>>();
    let mut catalogue = lock_catalogue();
    let mut result = Vec::new();
    for id in ids {
        let mut face = parsed.face(id).expect("parsed face").clone();
        let stable = format!("{digest}:{}", face.index);
        let record = FontFace {
            id: stable.clone(),
            family: face.families.first().map_or(String::new(), |f| f.0.clone()),
            name: face.post_script_name.clone(),
        };
        if !catalogue.faces.iter().any(|existing| existing.id == stable) {
            // A private family alias selects this exact face even when a
            // system or imported font has the same public family name.
            face.families.push((stable, ALIAS_LANGUAGE));
            catalogue.db.push_face_info(face);
            catalogue.faces.push(record.clone());
            catalogue.generation += 1;
            catalogue.shaper = None;
        }
        result.push(record);
    }
    Ok(result)
}

fn content_digest(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A font system over `db` for this process's reader: cosmic-text's own Han
/// fallback picks Japanese, Traditional or Simplified forms by the locale.
fn font_system(db: &fontdb::Database) -> FontSystem {
    FontSystem::new_with_locale_and_db_and_fallback(
        crate::fallback::Han::preferred().locale().into(),
        db.clone(),
        crate::fallback::platform(),
    )
}

/// The shaper of the catalogue as it stands, and its generation.
pub(crate) fn shared() -> (Shaper, u64) {
    let mut guard = lock_catalogue();
    let catalogue = &mut *guard;
    let db = &catalogue.db;
    let shaper = catalogue
        .shaper
        .get_or_insert_with(|| {
            Shaper(Arc::new(Mutex::new(Shaping {
                fonts: font_system(db),
                swash: SwashCache::new(),
            })))
        })
        .clone();
    (shaper, catalogue.generation)
}

/// A font system of the catalogue that no renderer shares: a test's own.
#[cfg(test)]
pub(crate) fn snapshot() -> FontSystem {
    font_system(&lock_catalogue().db)
}

pub(crate) fn generation() -> u64 {
    lock_catalogue().generation
}

#[cfg(windows)]
fn windows_monospace(db: &fontdb::Database) -> Option<&'static str> {
    ["Cascadia Mono", "Consolas", "Lucida Console", "Courier New"]
        .into_iter()
        .find(|name| covers(db, name, 'M'))
}

pub(crate) fn face_id(db: &fontdb::Database, family: &str) -> Option<fontdb::ID> {
    db.query(&fontdb::Query { families: &[fontdb::Family::Name(family)], ..Default::default() })
}

pub(crate) fn covers(db: &fontdb::Database, family: &str, character: char) -> bool {
    face_id(db, family)
        .and_then(|id| {
            db.with_face_data(id, |data, index| {
                ttf_parser::Face::parse(data, index)
                    .is_ok_and(|face| face.glyph_index(character).is_some())
            })
        })
        .unwrap_or(false)
}

/// Keeps usable font preferences. An empty name asks the renderer for its
/// default, which also covers a face saved on a different device.
pub fn resolve_fonts(mut primary: String, mut wide: String) -> (String, String) {
    if primary.is_empty() && wide.is_empty() {
        return (primary, wide);
    }
    let catalogue = lock_catalogue();
    if !primary.is_empty() && !covers(&catalogue.db, &primary, 'M') {
        primary.clear();
    }
    if !wide.is_empty() && face_id(&catalogue.db, &wide).is_none() {
        wide.clear();
    }
    (primary, wide)
}

/// A catalogue id is a family alias on that face, so it is used unchanged.
/// A public family name such as "PingFang SC" is not an id and passes through.
pub(crate) fn family_name(name: &str) -> String {
    name.to_owned()
}

fn published_faces(db: &fontdb::Database) -> Vec<FontFace> {
    db.faces()
        .filter(|face| !face.post_script_name.is_empty())
        .map(|face| FontFace {
            id: face.post_script_name.clone(),
            family: public_family(face),
            name: face.post_script_name.clone(),
        })
        .collect()
}

fn public_family(face: &fontdb::FaceInfo) -> String {
    face.families.iter().find(|(name, _)| name != &face.post_script_name).map_or_else(
        || face.families.first().map_or(String::new(), |family| family.0.clone()),
        |(name, _)| name.clone(),
    )
}

/// Puts each face's published id on its family list.
fn install_identity_aliases(db: &mut fontdb::Database) {
    let snapshot = db.faces().cloned().collect::<Vec<_>>();
    for mut face in snapshot {
        let mut changed = false;
        if !face.post_script_name.is_empty()
            && !face.families.iter().any(|(name, _)| name == &face.post_script_name)
        {
            face.families.push((face.post_script_name.clone(), ALIAS_LANGUAGE));
            changed = true;
        }
        if changed {
            db.remove_face(face.id);
            face.id = fontdb::ID::dummy();
            db.push_face_info(face);
        }
    }
}

/// Tables holding glyph images swash can paint: TrueType and CFF outlines,
/// and the colour bitmaps emoji ship as. `COLR` layers are drawn from `glyf`.
const DRAWABLE_GLYPH_TABLES: [&[u8; 4]; 6] = [b"glyf", b"CFF ", b"CFF2", b"sbix", b"CBDT", b"EBDT"];

/// Leaves out faces this renderer cannot draw.
///
/// iOS ships PingFang with Apple's `hvgl` outlines and nothing else. Kept,
/// such a face is chosen for its character map, so fallback never looks
/// further, and every glyph comes out empty: Chinese vanishes from the line.
fn drop_undrawable_faces(db: &mut fontdb::Database) {
    let undrawable = db
        .faces()
        .filter(|face| {
            !db.with_face_data(face.id, |data, index| {
                ttf_parser::RawFace::parse(data, index).is_ok_and(|raw| {
                    DRAWABLE_GLYPH_TABLES
                        .iter()
                        .any(|tag| raw.table(ttf_parser::Tag::from_bytes(tag)).is_some())
                })
            })
            .unwrap_or(false)
        })
        .map(|face| face.id)
        .collect::<Vec<_>>();
    for id in undrawable {
        db.remove_face(id);
    }
}

/// Some Apple fallback faces declare themselves monospaced but give space a
/// zero advance. cosmic-text's monospace fallback scaling then divides by
/// zero. Keep shaping those faces normally while retaining our grid snapping.
fn normalize_monospace_metadata(db: &mut fontdb::Database) {
    let invalid = db
        .faces()
        .filter(|face| face.monospaced)
        .filter_map(|face| {
            let valid = db
                .with_face_data(face.id, |data, index| {
                    ttf_parser::Face::parse(data, index)
                        .ok()
                        .and_then(|font| {
                            font.glyph_index(' ').and_then(|glyph| font.glyph_hor_advance(glyph))
                        })
                        .is_some_and(|advance| advance > 0)
                })
                .unwrap_or(false);
            (!valid).then(|| face.clone())
        })
        .collect::<Vec<_>>();
    for mut face in invalid {
        db.remove_face(face.id);
        face.monospaced = false;
        db.push_face_info(face);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real font's tables, as CoreText would hand them over.
    fn system_font_tables() -> Option<Vec<(u32, Vec<u8>)>> {
        let data = [
            "/System/Library/Fonts/Menlo.ttc",
            "/System/Library/Fonts/Supplemental/Courier New.ttf",
        ]
        .iter()
        .find_map(|path| std::fs::read(path).ok())?;
        let face = ttf_parser::RawFace::parse(&data, 0).ok()?;
        Some(
            face.table_records
                .into_iter()
                .filter_map(|record| {
                    let bytes = face.table(record.tag)?;
                    Some((record.tag.0, bytes.to_vec()))
                })
                .collect(),
        )
    }

    /// A private database holding `tables` as one font, as CoreText hands
    /// them over. Never the shared catalogue: other tests read its generation.
    fn database_of(tables: &[(u32, Vec<u8>)]) -> fontdb::Database {
        let mut builder = write_fonts::FontBuilder::new();
        for (tag, data) in tables {
            builder.add_raw(write_fonts::types::Tag::new(&tag.to_be_bytes()), data.clone());
        }
        let mut db = fontdb::Database::new();
        db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(builder.build())));
        db
    }

    #[test]
    fn a_face_with_no_outline_this_renderer_draws_is_left_out() {
        let Some(tables) = system_font_tables() else { return };
        // iOS ships PingFang with Apple's `hvgl` outlines only. A face kept
        // without outlines it can paint would be chosen for its cmap and
        // then draw every glyph as nothing.
        let hidden = tables
            .iter()
            .map(|(tag, data)| {
                let tag =
                    if &tag.to_be_bytes() == b"glyf" { u32::from_be_bytes(*b"hvgl") } else { *tag };
                (tag, data.clone())
            })
            .collect::<Vec<_>>();
        let mut undrawable = database_of(&hidden);
        assert!(!undrawable.is_empty(), "the rebuilt font still parses");
        drop_undrawable_faces(&mut undrawable);
        assert!(undrawable.is_empty());
        let mut drawable = database_of(&tables);
        drop_undrawable_faces(&mut drawable);
        assert!(!drawable.is_empty(), "outlines present");
    }

    /// No face the catalogue offers fallback is one it cannot draw.
    #[test]
    fn the_catalogue_holds_only_faces_it_can_draw() {
        let catalogue = lock_catalogue();
        let mut copy = catalogue.db.clone();
        let before = copy.len();
        drop_undrawable_faces(&mut copy);
        assert_eq!(copy.len(), before);
    }

    /// A tab shown for the first time finds the faces another tab already
    /// read: one font system for the process, not one per renderer.
    #[test]
    fn every_renderer_of_a_catalogue_shapes_with_one_font_system() {
        let (first, generation) = shared();
        let (second, again) = shared();
        assert_eq!(generation, again, "no test here registers a font");
        assert!(first.same(&second));
    }

    #[test]
    fn a_stored_font_from_another_device_uses_the_local_defaults() {
        let missing = "Cordis Missing Face".to_owned();
        assert_eq!(resolve_fonts(missing.clone(), missing), (String::new(), String::new()));
    }

    #[test]
    #[cfg(windows)]
    fn windows_prefers_cascadia_mono_and_falls_back_to_consolas() {
        let windows = std::env::var_os("WINDIR").unwrap();
        let directory = std::path::Path::new(&windows).join("Fonts");
        let mut available = fontdb::Database::new();
        available.load_font_file(directory.join("consola.ttf")).expect("Consolas");
        assert_eq!(windows_monospace(&available), Some("Consolas"));
        available.set_monospace_family("Consolas");
        let mut no_cjk = FontSystem::new_with_locale_and_db("en-US".into(), available);
        let (narrow, wide) = crate::renderer::measure_font(&mut no_cjk, 19.5, "", "")
            .expect("a machine without CJK fonts still has a terminal grid")
            .advances();
        assert_eq!(wide, narrow * 2.0);

        let catalogue = lock_catalogue();
        let expected =
            if covers(&catalogue.db, "Cascadia Mono", 'M') { "Cascadia Mono" } else { "Consolas" };
        let regular = catalogue
            .db
            .query(&fontdb::Query { families: &[fontdb::Family::Monospace], ..Default::default() })
            .unwrap();
        assert!(
            catalogue.db.face(regular).unwrap().families.iter().any(|(name, _)| name == expected)
        );
    }
}
