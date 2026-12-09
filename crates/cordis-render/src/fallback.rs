//! Where a glyph the chosen fonts lack is looked for.
//!
//! cosmic-text picks its list by target: macOS gets Apple's fonts, and every
//! other Unix — iOS included — gets Linux's (Noto, DejaVu), which no iPhone
//! has. There nothing is found, and a `◈` or `❯` an agent prints is drawn as
//! a missing glyph. iOS gets the Apple fonts it does ship; everywhere else
//! keeps upstream's list.

use glyphon::cosmic_text::Fallback;
use unicode_script::Script;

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

    /// The reader of this process: the system's preferred languages.
    pub(crate) fn preferred() -> Self {
        static PREFERRED: std::sync::OnceLock<Han> = std::sync::OnceLock::new();
        *PREFERRED.get_or_init(|| {
            let languages: Vec<String> = sys_locale::get_locales().collect();
            Self::of(languages.iter().map(String::as_str))
        })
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

    /// What double-width text is drawn in when no family was chosen for it,
    /// the first one installed. PingFang is a download on some Macs, and an
    /// iPhone's has no outlines this renderer draws.
    pub(crate) fn families(self) -> &'static [&'static str] {
        #[cfg(target_os = "macos")]
        return match self {
            Self::Japanese => &["Hiragino Sans", "Hiragino Kaku Gothic ProN", "PingFang SC"],
            Self::Traditional => &["PingFang TC", "Heiti TC", "PingFang SC"],
            Self::HongKong => &["PingFang HK", "PingFang TC", "Heiti TC", "PingFang SC"],
            Self::Korean => &["Apple SD Gothic Neo", "PingFang SC"],
            Self::Simplified => &["PingFang SC", "Hiragino Sans GB", "Heiti SC"],
        };
        #[cfg(target_os = "ios")]
        return match self {
            Self::Japanese => &["Hiragino Sans", "PingFang SC"],
            Self::Traditional => &["PingFang TC", "PingFang SC", "Hiragino Sans"],
            Self::HongKong => &["PingFang HK", "PingFang TC", "PingFang SC", "Hiragino Sans"],
            Self::Korean => &["Apple SD Gothic Neo", "PingFang SC", "Hiragino Sans"],
            Self::Simplified => &["PingFang SC", "Hiragino Sans GB", "Hiragino Sans"],
        };
        #[cfg(windows)]
        return match self {
            Self::Japanese => &["Yu Gothic UI", "Meiryo UI", "Meiryo", "MS Gothic"],
            Self::Traditional => &["Microsoft JhengHei UI", "Microsoft JhengHei", "MingLiU"],
            Self::HongKong => {
                &["Microsoft JhengHei UI", "Microsoft JhengHei", "MingLiU_HKSCS", "MingLiU"]
            }
            Self::Korean => &["Malgun Gothic", "Microsoft YaHei UI"],
            Self::Simplified => &["Microsoft YaHei UI", "Microsoft YaHei", "SimSun"],
        };
        #[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
        return match self {
            Self::Japanese => &["Noto Sans CJK JP", "Noto Sans Mono CJK JP", "Source Han Sans JP"],
            Self::Traditional => {
                &["Noto Sans CJK TC", "Noto Sans Mono CJK TC", "Source Han Sans TC"]
            }
            Self::HongKong => &["Noto Sans CJK HK", "Noto Sans CJK TC", "Source Han Sans HC"],
            Self::Korean => &["Noto Sans CJK KR", "Noto Sans Mono CJK KR", "Source Han Sans K"],
            Self::Simplified => &[
                "Noto Sans CJK SC",
                "Noto Sans Mono CJK SC",
                "Source Han Sans SC",
                "WenQuanYi Micro Hei",
            ],
        };
    }
}

/// [`Han::families`] for this process's reader.
pub(crate) fn wide_families() -> &'static [&'static str] {
    Han::preferred().families()
}

/// Where a one-column symbol the chosen face lacks is drawn from, before
/// colour emoji: `⏺` and `⏸`, which an agent prints on every line.
///
/// A character whose emoji form is its default — `✅`, `⭐` — the terminal
/// gives two columns, and a run of those still reaches the emoji face. One
/// given one column is text, as Terminal and Ghostty draw it; the platform's
/// lists put colour emoji before every symbol face, and a blue button the
/// size of a glyph lands in the line.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) const TEXT_SYMBOL_FAMILIES: &[&str] = &["Apple Symbols", "STIX Two Math"];
#[cfg(windows)]
pub(crate) const TEXT_SYMBOL_FAMILIES: &[&str] = &["Segoe UI Symbol", "Cambria Math"];
#[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
pub(crate) const TEXT_SYMBOL_FAMILIES: &[&str] =
    &["Noto Sans Symbols", "Noto Sans Symbols 2", "DejaVu Sans"];

/// Where a two-column cluster the wide face lacks is drawn from first: the
/// terminal gave `⚡` two columns because its emoji form is its default, and
/// the fallback lists reach a text face that has it (Menlo) before emoji.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) const EMOJI_FAMILIES: &[&str] = &["Apple Color Emoji"];
#[cfg(windows)]
pub(crate) const EMOJI_FAMILIES: &[&str] = &["Segoe UI Emoji"];
#[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
pub(crate) const EMOJI_FAMILIES: &[&str] = &["Noto Color Emoji"];

/// Whether a face draws colour emoji: cosmic-text's own test, by name.
pub(crate) fn is_emoji_face(post_script_name: &str) -> bool {
    post_script_name.contains("Emoji")
}

/// The fallback list for the platform this renderer runs on.
#[cfg(target_os = "ios")]
pub(crate) fn platform() -> impl Fallback {
    AppleMobile
}

/// The fallback list for the platform this renderer runs on.
#[cfg(not(target_os = "ios"))]
pub(crate) fn platform() -> impl Fallback {
    glyphon::cosmic_text::PlatformFallback
}

/// Fonts every iPhone and iPad has, with outlines swash can draw. CoreText
/// draws the symbols agents and TUIs print (`◈ ❯ ✓ ╭ →`) from Menlo.
/// PingFang is absent on purpose: iOS ships it as `hvgl` only. The wide
/// families ([`Han::families`]) name it first all the same: the catalogue
/// leaves out a face it cannot draw, and a later iOS that ships outlines
/// gets it.
#[cfg_attr(not(any(target_os = "ios", test)), allow(dead_code))]
struct AppleMobile;

impl Fallback for AppleMobile {
    fn common_fallback(&self) -> &[&'static str] {
        &["Menlo", "Apple Symbols", "Hiragino Sans", "Apple SD Gothic Neo", "Zapf Dingbats"]
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        &[".LastResort"]
    }

    fn script_fallback(&self, script: Script, _locale: &str) -> &[&'static str] {
        match script {
            Script::Han | Script::Hiragana | Script::Katakana => &["Hiragino Sans"],
            Script::Hangul => &["Apple SD Gothic Neo"],
            _ => &[],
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

    /// Each reader's own forms first: Hiragino for Japanese, the TC faces
    /// for Taiwan, the SC ones for the mainland. Never one list for all.
    #[test]
    fn each_reader_gets_their_own_wide_faces() {
        let first = |han: Han| han.families()[0];
        for han in [Han::Japanese, Han::Traditional, Han::Simplified, Han::Korean] {
            let others = [Han::Japanese, Han::Traditional, Han::Simplified, Han::Korean];
            for other in others.into_iter().filter(|other| *other != han) {
                assert_ne!(first(han), first(other), "{han:?} and {other:?}");
            }
        }
        #[cfg(target_os = "macos")]
        {
            assert_eq!(first(Han::Japanese), "Hiragino Sans");
            assert_eq!(first(Han::Traditional), "PingFang TC");
            assert_eq!(first(Han::HongKong), "PingFang HK");
            assert_eq!(first(Han::Simplified), "PingFang SC");
        }
    }

    #[test]
    fn the_mobile_list_names_no_font_it_cannot_draw() {
        let list = AppleMobile;
        assert!(list.common_fallback().contains(&"Menlo"));
        for script in
            [Script::Han, Script::Hiragana, Script::Katakana, Script::Hangul, Script::Latin]
        {
            assert!(
                !list.script_fallback(script, "zh-CN").iter().any(|name| name.contains("PingFang"))
            );
        }
        assert!(!list.common_fallback().iter().any(|name| name.contains("PingFang")));
    }
}
