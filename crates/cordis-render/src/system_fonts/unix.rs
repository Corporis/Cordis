//! The fonts of a Unix other than Apple's, as fontdb finds them in its font
//! folders.

use glyphon::cosmic_text::{Fallback, PlatformFallback};
use glyphon::fontdb;

use super::Han;

pub(crate) use super::NoOutlines as Outlines;

/// Where a one-column symbol the chosen face lacks is drawn as text.
pub(crate) const TEXT_SYMBOL_FAMILIES: &[&str] =
    &["Noto Sans Symbols", "Noto Sans Symbols 2", "DejaVu Sans"];

/// Where a two-column symbol is drawn as emoji.
pub(crate) const EMOJI_FAMILIES: &[&str] = &["Noto Color Emoji"];

pub(crate) fn load(db: &mut fontdb::Database) {
    db.load_system_fonts();
}

/// fontdb's own: whatever the system's configuration names.
pub(crate) fn monospace(_db: &fontdb::Database) -> Option<&'static str> {
    None
}

/// cosmic-text's own list for Unix.
pub(crate) fn fallback(_languages: &[String]) -> impl Fallback + 'static {
    PlatformFallback
}

pub(crate) fn wide_families(languages: &[String]) -> Vec<String> {
    let families: &[&str] = match Han::of(languages.iter().map(String::as_str)) {
        Han::Japanese => &["Noto Sans CJK JP", "Noto Sans Mono CJK JP", "Source Han Sans JP"],
        Han::Traditional => &["Noto Sans CJK TC", "Noto Sans Mono CJK TC", "Source Han Sans TC"],
        Han::HongKong => &["Noto Sans CJK HK", "Noto Sans CJK TC", "Source Han Sans HC"],
        Han::Korean => &["Noto Sans CJK KR", "Noto Sans Mono CJK KR", "Source Han Sans K"],
        Han::Simplified => &[
            "Noto Sans CJK SC",
            "Noto Sans Mono CJK SC",
            "Source Han Sans SC",
            "WenQuanYi Micro Hei",
        ],
    };
    families.iter().map(|family| (*family).to_owned()).collect()
}
