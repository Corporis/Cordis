//! A Mac's and an iPhone's fonts, as CoreText has them.
//!
//! Both are asked the same way. CoreText lists every font this process may
//! use, by the file it lives in — a Mac's downloaded PingFang as well as its
//! system folders, an iPhone's private PingFang as well as its public faces —
//! and says where a missing glyph is looked for, in the reader's languages'
//! order. Its outlines draw the faces swash cannot read: iOS ships PingFang
//! with Apple's `hvgl` outlines and nothing else, and a Mac keeps one such
//! copy too.

use std::collections::{BTreeSet, HashMap};
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};

use glyphon::cosmic_text::{Command, Fallback};
use glyphon::fontdb;
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CFURL, CGPoint,
};
use objc2_core_graphics::{CGPath, CGPathElement, CGPathElementType};
use objc2_core_text::{
    CTFont, CTFontCollection, CTFontDescriptor, CTFontManagerCreateFontDescriptorsFromURL,
    kCTFontFamilyNameAttribute, kCTFontNameAttribute, kCTFontURLAttribute,
    kCTFontVariationAttribute,
};
use unicode_script::Script;
use zeno::Vector;

/// The monospace family a terminal is drawn in when none was chosen.
const MONOSPACE: &str = "Menlo";

/// Where a one-column symbol the chosen face lacks is drawn as text
/// ([`crate::system_fonts`]).
pub(crate) const TEXT_SYMBOL_FAMILIES: &[&str] = &["Apple Symbols", "STIX Two Math"];

/// Where a two-column symbol is drawn as emoji.
pub(crate) const EMOJI_FAMILIES: &[&str] = &["Apple Color Emoji"];

/// Adds every font file CoreText lists to `db`.
pub(crate) fn load(db: &mut fontdb::Database) {
    for path in font_files() {
        // A file that will not parse is one font fewer, not a failure.
        let _ = db.load_font_file(&path);
    }
}

pub(crate) fn monospace(db: &fontdb::Database) -> Option<&'static str> {
    crate::fonts::covers(db, MONOSPACE, 'M').then_some(MONOSPACE)
}

/// CoreText's own fallback for the grid's face, in the reader's languages:
/// what every other Apple app draws a missing glyph in.
pub(crate) fn fallback(languages: &[String]) -> impl Fallback + 'static {
    Cascade(cascade(languages))
}

/// The same list: CoreText puts the reader's own Han forms first, and the
/// first that has a wide glyph is the wide face.
pub(crate) fn wide_families(languages: &[String]) -> Vec<String> {
    cascade(languages).iter().map(|family| (*family).to_owned()).collect()
}

struct Cascade(&'static [&'static str]);

impl Fallback for Cascade {
    fn common_fallback(&self) -> &[&'static str] {
        self.0
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        &[".LastResort"]
    }

    fn script_fallback(&self, _script: Script, _locale: &str) -> &[&'static str] {
        &[]
    }
}

/// The families CoreText falls back to from the grid's face for
/// `languages`, best first, each once. Asked once per list of languages;
/// a font system holds its list for the process.
fn cascade(languages: &[String]) -> &'static [&'static str] {
    type Lists = Mutex<Vec<(Vec<String>, &'static [&'static str])>>;
    static LISTS: OnceLock<Lists> = OnceLock::new();
    let lists = LISTS.get_or_init(Lists::default);
    let mut lists = lists.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, list)) = lists.iter().find(|(asked, _)| asked == languages) {
        return list;
    }
    let mut seen = BTreeSet::new();
    let families: Vec<&'static str> = cascade_families(languages)
        .into_iter()
        .filter(|family| seen.insert(family.clone()))
        .map(|family| &*Box::leak(family.into_boxed_str()))
        .collect();
    let list: &'static [&'static str] = Box::leak(families.into_boxed_slice());
    lists.push((languages.to_vec(), list));
    list
}

fn cascade_families(languages: &[String]) -> Vec<String> {
    let languages: Vec<CFRetained<CFString>> =
        languages.iter().map(|language| CFString::from_str(language)).collect();
    let languages = CFArray::from_retained_objects(&languages);
    // SAFETY: a plain name, no matrix.
    let grid =
        unsafe { CTFont::with_name(&CFString::from_static_str(MONOSPACE), 13.0, std::ptr::null()) };
    // SAFETY: the array holds language identifiers, as CoreText asks.
    let Some(list) = (unsafe { grid.default_cascade_list_for_languages(Some(languages.as_ref())) })
    else {
        return Vec::new();
    };
    // SAFETY: CoreText documents the array as holding font descriptors.
    let list: &CFArray<CTFontDescriptor> = unsafe { list.cast_unchecked() };
    list.iter()
        .filter_map(|descriptor| string(&descriptor, unsafe { kCTFontFamilyNameAttribute }))
        .collect()
}

fn font_files() -> BTreeSet<PathBuf> {
    // SAFETY: no options: every font available to this process.
    let collection = unsafe { CTFontCollection::from_available_fonts(None) };
    // SAFETY: the collection was just made and is not shared.
    let Some(descriptors) = (unsafe { collection.matching_font_descriptors() }) else {
        return BTreeSet::new();
    };
    // SAFETY: CoreText documents the array as holding font descriptors.
    let descriptors: &CFArray<CTFontDescriptor> = unsafe { descriptors.cast_unchecked() };
    descriptors
        .iter()
        .filter_map(|descriptor| {
            // SAFETY: the key is CoreText's own immutable constant.
            let url = unsafe { descriptor.attribute(kCTFontURLAttribute) }?;
            url.downcast::<CFURL>().ok()?.to_file_path()
        })
        .collect()
}

/// A string attribute of a descriptor.
fn string(descriptor: &CTFontDescriptor, key: &CFString) -> Option<String> {
    // SAFETY: the key is one of CoreText's attribute names.
    let value = unsafe { descriptor.attribute(key) }?;
    Some(value.downcast::<CFString>().ok()?.to_string())
}

/// A CoreText object shared between the threads that draw. CoreText's fonts
/// and descriptors are immutable, and Apple documents them as safe to use
/// from any thread.
struct Shared<T: ?Sized>(CFRetained<T>);

// SAFETY: see above; only immutable CoreText objects are wrapped.
unsafe impl<T: ?Sized> Send for Shared<T> {}
// SAFETY: as above.
unsafe impl<T: ?Sized> Sync for Shared<T> {}

/// A face whose outlines swash cannot read, opened in CoreText: one face of
/// one file, so a glyph id names the same glyph it names in the catalogue.
pub(crate) struct Outlines {
    face: Shared<CTFontDescriptor>,
    /// The face at each weight and size asked for.
    sized: HashMap<(u16, u32), Shared<CTFont>>,
}

/// How many weights and sizes of one face are kept: a zoom asks for a new
/// size, and the old ones go.
const SIZED: usize = 16;

/// `wght`, as CoreText names a variation axis.
const WGHT: i32 = i32::from_be_bytes(*b"wght");

impl Outlines {
    /// Whether this platform reads the outlines of `face` when swash
    /// cannot: Apple's `hvgl`.
    pub(crate) fn readable(face: &ttf_parser::RawFace<'_>) -> bool {
        face.table(ttf_parser::Tag::from_bytes(b"hvgl")).is_some()
    }

    /// `face` in CoreText, from its own file. A face that came from bytes
    /// rather than a file (an imported font) is not opened.
    pub(crate) fn open(face: &fontdb::FaceInfo) -> Option<Self> {
        let path = match &face.source {
            fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => path,
            fontdb::Source::Binary(_) => return None,
        };
        let url = CFURL::from_file_path(path)?;
        // SAFETY: a file URL CoreText reads, and nothing else.
        let descriptors = unsafe { CTFontManagerCreateFontDescriptorsFromURL(&url) }?;
        // SAFETY: CoreText documents the array as holding font descriptors.
        let descriptors: &CFArray<CTFontDescriptor> = unsafe { descriptors.cast_unchecked() };
        // A collection's faces by PostScript name: another copy of the same
        // name elsewhere (a Mac's downloaded PingFang) numbers its glyphs
        // differently.
        let descriptor = descriptors.iter().find(|descriptor| {
            string(descriptor, unsafe { kCTFontNameAttribute }).as_deref()
                == Some(face.post_script_name.as_str())
        })?;
        Some(Self { face: Shared(descriptor), sized: HashMap::new() })
    }

    /// The outline of `glyph` at `weight` and `size` pixels, y up from the
    /// baseline. CoreText maps the weight onto the face's own axes, as it
    /// does for every app that draws it.
    pub(crate) fn outline(&mut self, glyph: u16, weight: u16, size: f32) -> Option<Vec<Command>> {
        if self.sized.len() >= SIZED {
            self.sized.clear();
        }
        let face = &self.face.0;
        let font = self.sized.entry((weight, size.to_bits())).or_insert_with(|| {
            let axis = CFNumber::new_i32(WGHT);
            let value = CFNumber::new_f64(f64::from(weight));
            let variation = CFDictionary::<CFNumber, CFNumber>::from_slices(&[&axis], &[&value]);
            // SAFETY: CoreText's own key, a dictionary of the type it names.
            let key: &CFString = unsafe { kCTFontVariationAttribute };
            let variation: &CFType = &variation;
            let attributes = CFDictionary::<CFString, CFType>::from_slices(&[key], &[variation]);
            // SAFETY: the attributes are CoreText's, of the types it documents.
            let weighted = unsafe { face.copy_with_attributes(attributes.as_ref()) };
            // SAFETY: no matrix.
            Shared(unsafe {
                CTFont::with_font_descriptor(&weighted, f64::from(size), std::ptr::null())
            })
        });
        // SAFETY: a glyph id of this face, no matrix.
        let path = unsafe { font.0.path_for_glyph(glyph, std::ptr::null()) }?;
        let mut commands = Vec::new();
        // SAFETY: the applier only reads the element CoreGraphics hands it,
        // and `commands` outlives the call.
        unsafe {
            CGPath::apply(Some(&path), (&raw mut commands).cast(), Some(element));
        }
        Some(commands)
    }
}

/// One element of a path, as a command.
unsafe extern "C-unwind" fn element(info: *mut c_void, element: NonNull<CGPathElement>) {
    // SAFETY: `info` is the `Vec` `outline` passed, and the element is
    // CoreGraphics' own, alive for the call.
    let (commands, element) = unsafe { (&mut *info.cast::<Vec<Command>>(), element.as_ref()) };
    let points = |count: usize| -> Vec<Vector> {
        // SAFETY: CoreGraphics gives each element type its count of points.
        let points = unsafe { std::slice::from_raw_parts(element.points.as_ptr(), count) };
        points.iter().map(|&CGPoint { x, y }| Vector::new(x as f32, y as f32)).collect()
    };
    commands.push(match element.r#type {
        CGPathElementType::MoveToPoint => Command::MoveTo(points(1)[0]),
        CGPathElementType::AddLineToPoint => Command::LineTo(points(1)[0]),
        CGPathElementType::AddQuadCurveToPoint => {
            let p = points(2);
            Command::QuadTo(p[0], p[1])
        }
        CGPathElementType::AddCurveToPoint => {
            let p = points(3);
            Command::CurveTo(p[0], p[1], p[2])
        }
        CGPathElementType::CloseSubpath => Command::Close,
        _ => return,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Mac keeps a copy of the iPhone's PingFang: `hvgl` outlines and
    /// nothing else.
    const HVGL_PINGFANG: &str = "/System/Library/PrivateFrameworks/FontServices.framework/Versions/A/Resources/Reserved/PingFangUI.ttc";

    fn hvgl_face(post_script_name: &str) -> Option<(fontdb::Database, fontdb::FaceInfo)> {
        let mut db = fontdb::Database::new();
        db.load_font_file(HVGL_PINGFANG).ok()?;
        let face = db.faces().find(|face| face.post_script_name == post_script_name).cloned()?;
        Some((db, face))
    }

    #[test]
    fn a_reader_of_chinese_falls_back_to_pingfang_before_japanese_faces() {
        let families = wide_families(&["zh-Hans-CN".to_owned()]);
        let pingfang = families.iter().position(|family| family == "PingFang SC");
        let hiragino = families.iter().position(|family| family == "Hiragino Sans");
        assert!(pingfang.is_some(), "{families:?}");
        assert!(pingfang < hiragino.or(Some(usize::MAX)), "{families:?}");
        let japanese = wide_families(&["ja-JP".to_owned()]);
        assert!(
            japanese.iter().position(|family| family == "Hiragino Sans")
                < japanese.iter().position(|family| family == "PingFang SC"),
            "{japanese:?}"
        );
    }

    #[test]
    fn an_hvgl_face_is_outlined_by_coretext_at_the_weight_asked() {
        let Some((db, face)) = hvgl_face("PingFangSC-Medium") else { return };
        let readable = db.with_face_data(face.id, |data, index| {
            ttf_parser::RawFace::parse(data, index).is_ok_and(|raw| Outlines::readable(&raw))
        });
        assert_eq!(readable, Some(true));
        let glyph = db
            .with_face_data(face.id, |data, index| {
                ttf_parser::Face::parse(data, index).ok()?.glyph_index('这').map(|id| id.0)
            })
            .flatten()
            .expect("PingFang has 这");
        let mut outlines = Outlines::open(&face).expect("a file CoreText reads");
        let regular = outlines.outline(glyph, 400, 100.0).expect("an outline");
        let semibold = outlines.outline(glyph, 600, 100.0).expect("an outline");
        assert!(regular.len() > 10, "{}", regular.len());
        let reach = |commands: &[Command]| {
            let mut bounds = (f32::MAX, f32::MIN);
            for command in commands {
                if let Command::MoveTo(point) | Command::LineTo(point) = command {
                    bounds = (bounds.0.min(point.x), bounds.1.max(point.x));
                }
            }
            bounds
        };
        let (left, right) = reach(&regular);
        assert!(left >= 0.0 && right <= 100.0 && right - left > 60.0, "{left}..{right}");
        assert_ne!(regular, semibold, "the weight reaches CoreText");
    }

    #[test]
    fn a_face_from_bytes_is_not_opened() {
        let Some((_, mut face)) = hvgl_face("PingFangSC-Medium") else { return };
        face.source = fontdb::Source::Binary(std::sync::Arc::new(Vec::<u8>::new()));
        assert!(Outlines::open(&face).is_none());
    }
}
