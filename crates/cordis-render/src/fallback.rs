//! Where a glyph the chosen fonts lack is looked for.
//!
//! cosmic-text picks its list by target: macOS gets Apple's fonts, and every
//! other Unix — iOS included — gets Linux's (Noto, DejaVu), which no iPhone
//! has. There nothing is found, and a `◈` or `❯` an agent prints is drawn as
//! a missing glyph. iOS gets the Apple fonts it does ship; everywhere else
//! keeps upstream's list.

use glyphon::cosmic_text::Fallback;
use unicode_script::Script;

/// What double-width text is drawn in when no family was chosen for it, the
/// first one installed. PingFang is a download on some Macs.
#[cfg(target_os = "macos")]
pub(crate) const WIDE_FAMILIES: &[&str] = &["PingFang SC", "Hiragino Sans GB", "Heiti SC"];
#[cfg(windows)]
pub(crate) const WIDE_FAMILIES: &[&str] = &["Microsoft YaHei UI", "Microsoft YaHei", "SimSun"];
#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) const WIDE_FAMILIES: &[&str] =
    &["Noto Sans CJK SC", "Noto Sans Mono CJK SC", "Source Han Sans SC", "WenQuanYi Micro Hei"];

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
/// PingFang is absent on purpose: iOS ships it as `hvgl` only.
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
