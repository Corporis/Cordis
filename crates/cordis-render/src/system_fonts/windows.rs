//! Windows' fonts, as its font folder has them.

use glyphon::cosmic_text::{Fallback, PlatformFallback};
use glyphon::fontdb;

use super::Han;

pub(crate) use super::NoOutlines as Outlines;

/// Where a one-column symbol the chosen face lacks is drawn as text.
pub(crate) const TEXT_SYMBOL_FAMILIES: &[&str] = &["Segoe UI Symbol", "Cambria Math"];

/// Where a two-column symbol is drawn as emoji.
pub(crate) const EMOJI_FAMILIES: &[&str] = &["Segoe UI Emoji"];

pub(crate) fn load(db: &mut fontdb::Database) {
    db.load_system_fonts();
}

pub(crate) fn monospace(db: &fontdb::Database) -> Option<&'static str> {
    ["Cascadia Mono", "Consolas", "Lucida Console", "Courier New"]
        .into_iter()
        .find(|name| crate::fonts::covers(db, name, 'M'))
}

/// cosmic-text's own list for Windows.
pub(crate) fn fallback(_languages: &[String]) -> impl Fallback + 'static {
    PlatformFallback
}

pub(crate) fn wide_families(languages: &[String]) -> Vec<String> {
    let families: &[&str] = match Han::of(languages.iter().map(String::as_str)) {
        Han::Japanese => &["Yu Gothic UI", "Meiryo UI", "Meiryo", "MS Gothic"],
        Han::Traditional => &["Microsoft JhengHei UI", "Microsoft JhengHei", "MingLiU"],
        Han::HongKong => {
            &["Microsoft JhengHei UI", "Microsoft JhengHei", "MingLiU_HKSCS", "MingLiU"]
        }
        Han::Korean => &["Malgun Gothic", "Microsoft YaHei UI"],
        Han::Simplified => &["Microsoft YaHei UI", "Microsoft YaHei", "SimSun"],
    };
    families.iter().map(|family| (*family).to_owned()).collect()
}
