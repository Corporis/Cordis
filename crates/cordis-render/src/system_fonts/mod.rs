//! What the platform says about its fonts.
//!
//! Every platform answers the same questions, each in its own file, and the
//! rest of the crate asks them here and names no platform:
//!
//! - [`load`]: every font the platform offers, into the catalogue.
//! - [`monospace`]: the family the grid is drawn in when none was chosen.
//! - [`fallback`]: where a glyph the chosen faces lack is looked for, in
//!   the order this reader's languages want.
//! - [`wide_families`]: what double-width text is drawn in when no family
//!   was chosen, best first.
//! - [`TEXT_SYMBOL_FAMILIES`] and [`EMOJI_FAMILIES`]: where a symbol is
//!   drawn as text, and where as emoji.
//! - [`Outlines`]: a face whose outlines swash cannot read and the platform
//!   can — Apple's `hvgl` PingFang — opened to draw from
//!   ([`crate::outlined`]). A platform with none says so with
//!   [`NoOutlines`].
//!
//! Apple asks CoreText, which a Mac and an iPhone share: one file for both.
//! Windows and the other Unixes read their font folders through fontdb.

use std::sync::OnceLock;

#[cfg(target_vendor = "apple")]
mod apple;
#[cfg(target_vendor = "apple")]
use apple as system;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;

#[cfg(not(any(target_vendor = "apple", windows)))]
mod unix;
#[cfg(not(any(target_vendor = "apple", windows)))]
use unix as system;

pub(crate) use system::{EMOJI_FAMILIES, Outlines, TEXT_SYMBOL_FAMILIES, load, monospace};

/// The reader's languages, as BCP 47 tags in order of preference.
pub(crate) fn languages() -> &'static [String] {
    static LANGUAGES: OnceLock<Vec<String>> = OnceLock::new();
    LANGUAGES.get_or_init(|| sys_locale::get_locales().collect())
}

/// Where a glyph the chosen faces lack is looked for, for this reader.
pub(crate) fn fallback() -> impl glyphon::cosmic_text::Fallback + 'static {
    system::fallback(languages())
}

/// What double-width text is drawn in when no family was chosen, best
/// first, for this reader. Asked of the platform once.
pub(crate) fn wide_families() -> &'static [String] {
    static WIDE: OnceLock<Vec<String>> = OnceLock::new();
    WIDE.get_or_init(|| system::wide_families(languages()))
}

/// Whether a face draws colour emoji: cosmic-text's own test, by name.
pub(crate) fn is_emoji_face(post_script_name: &str) -> bool {
    post_script_name.contains("Emoji")
}

/// The outlines of a platform that draws no face swash cannot: there are
/// none to open.
#[cfg_attr(target_vendor = "apple", allow(dead_code))]
pub(crate) enum NoOutlines {}

#[cfg_attr(target_vendor = "apple", allow(dead_code))]
impl NoOutlines {
    pub(crate) fn readable(_face: &ttf_parser::RawFace<'_>) -> bool {
        false
    }

    pub(crate) fn open(_face: &glyphon::fontdb::FaceInfo) -> Option<Self> {
        None
    }

    pub(crate) fn outline(
        &self,
        _glyph: u16,
        _weight: u16,
        _size: f32,
    ) -> Option<Vec<glyphon::cosmic_text::Command>> {
        match *self {}
    }
}

/// Which of the CJK languages a reader reads Han characters as. The same
/// code point is drawn differently in each: `骨`, `直` and `誤` are not the
/// same shapes in Japan, in Taiwan and in mainland China.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Han {
    Simplified,
    Traditional,
    HongKong,
    Japanese,
    Korean,
}

impl Han {
    /// The first CJK language among a reader's preferred ones, as BCP 47
    /// tags in order of preference. Simplified Chinese when there is none.
    pub(crate) fn of<'a>(languages: impl IntoIterator<Item = &'a str>) -> Self {
        for language in languages {
            let tag = language.to_ascii_lowercase().replace('_', "-");
            let mut parts = tag.split('-');
            match parts.next() {
                Some("ja") => return Self::Japanese,
                Some("ko") => return Self::Korean,
                Some("zh" | "yue") => {
                    let rest: Vec<&str> = parts.collect();
                    return if rest.iter().any(|part| matches!(*part, "hk" | "mo")) {
                        Self::HongKong
                    } else if rest.iter().any(|part| matches!(*part, "hant" | "tw")) {
                        Self::Traditional
                    } else {
                        Self::Simplified
                    };
                }
                _ => {}
            }
        }
        Self::Simplified
    }

    /// The reader of this process.
    pub(crate) fn preferred() -> Self {
        Self::of(languages().iter().map(String::as_str))
    }

    /// The locale cosmic-text is told, which its own Han fallback reads.
    pub(crate) fn locale(self) -> &'static str {
        match self {
            Self::Simplified => "zh-CN",
            Self::Traditional => "zh-TW",
            Self::HongKong => "zh-HK",
            Self::Japanese => "ja-JP",
            Self::Korean => "ko-KR",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn han_is_read_as_the_first_cjk_language_preferred() {
        assert_eq!(Han::of(["en-US"]), Han::Simplified);
        assert_eq!(Han::of(["en-US", "ja-JP", "zh-Hans"]), Han::Japanese);
        assert_eq!(Han::of(["zh-Hant-TW"]), Han::Traditional);
        assert_eq!(Han::of(["zh_TW"]), Han::Traditional);
        assert_eq!(Han::of(["zh-Hant-HK"]), Han::HongKong);
        assert_eq!(Han::of(["yue-Hant-HK"]), Han::HongKong);
        assert_eq!(Han::of(["zh-Hans-CN"]), Han::Simplified);
        assert_eq!(Han::of(["ko-KR"]), Han::Korean);
        assert_eq!(Han::of(["fr-FR", "zh-MO"]), Han::HongKong);
    }

    /// Each reader's own forms first: a Japanese reader's wide face is not a
    /// Chinese reader's, nor a Taiwanese reader's a mainland one's. Readers
    /// whose faces this machine lacks say nothing.
    #[test]
    fn each_reader_gets_their_own_wide_faces() {
        let fonts = crate::fonts::snapshot();
        let readers = ["ja-JP", "zh-Hant-TW", "zh-Hans-CN", "ko-KR"];
        let firsts: Vec<Option<String>> = readers
            .iter()
            .map(|language| {
                system::wide_families(&[(*language).to_owned()])
                    .into_iter()
                    .find(|family| crate::fonts::covers(fonts.db(), family, '中'))
            })
            .collect();
        for (i, first) in firsts.iter().enumerate() {
            for (j, other) in firsts.iter().enumerate().skip(i + 1) {
                if first.is_some() && other.is_some() {
                    assert_ne!(first, other, "{} and {}", readers[i], readers[j]);
                }
            }
        }
        if cfg!(target_vendor = "apple") {
            assert_eq!(firsts[0].as_deref(), Some("Hiragino Sans"));
            assert_eq!(firsts[1].as_deref(), Some("PingFang TC"));
            assert_eq!(firsts[2].as_deref(), Some("PingFang SC"));
        }
    }
}
