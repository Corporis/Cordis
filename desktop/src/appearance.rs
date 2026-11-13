//! How the window and its terminals look: light or dark, the theme, the
//! glass, and the faces the grid is drawn in. The Mac `Palette.chosen` and
//! `WorkspaceAppearance`, and the keys `TerminalFonts` keeps.
//!
//! One place decides which colours a terminal is drawn in, and the same
//! colours are what the far side is told: a screen drawn light while a
//! program was told "dark" is worse than either mistake alone.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tether_ffi::{ColorValue, TerminalPalette};

/// Settings ▸ Appearance ▸ Appearance: the window follows the system, or not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scheme {
    #[default]
    System,
    Light,
    Dark,
}

impl Scheme {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    /// Anything unknown follows the system.
    pub fn parse(value: &str) -> Self {
        match value {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    pub fn stored(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    /// Whether the terminal is dark, given whether the window is.
    pub fn is_dark(self, window_dark: bool) -> bool {
        match self {
            Self::System => window_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }

    /// Light or dark without asking the window; `None` follows the system.
    pub fn forced(self) -> Option<bool> {
        match self {
            Self::System => None,
            Self::Light => Some(false),
            Self::Dark => Some(true),
        }
    }
}

/// Settings ▸ Appearance ▸ Theme. Frosted Glass draws the classic colours
/// over a see-through window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    Soft,
    Classic,
    Frosted,
}

impl Theme {
    pub const ALL: [Self; 3] = [Self::Soft, Self::Classic, Self::Frosted];

    /// Anything unknown is the default.
    pub fn parse(value: &str) -> Self {
        match value {
            "classic" => Self::Classic,
            "frosted" => Self::Frosted,
            _ => Self::Soft,
        }
    }

    pub fn stored(self) -> &'static str {
        match self {
            Self::Soft => "soft",
            Self::Classic => "classic",
            Self::Frosted => "frosted",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Soft => "Soft",
            Self::Classic => "Classic",
            Self::Frosted => "Frosted Glass",
        }
    }
}

/// A terminal palette as `#RRGGBB` sRGB: the sixteen ANSI colours are
/// eight normal, then eight bright.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    pub background: u32,
    pub foreground: u32,
    pub cursor: u32,
    pub ansi: [u32; 16],
}

/// `Palette.dark`.
pub const DARK: Colors = Colors {
    background: 0x12141A,
    foreground: 0xDEE0E6,
    cursor: 0xDEE0E6,
    ansi: [
        0x292B33, 0xFF3B30, 0x30D158, 0xFF9F0A, 0x0A84FF, 0xBF5AF2, 0x64D2FF, 0xEBEBF5, //
        0x636366, 0xFF6961, 0x4ADE80, 0xFFD60A, 0x409CFF, 0xDA8FFF, 0x8BDEFF, 0xFFFFFF,
    ],
};

/// `Palette.light`.
pub const LIGHT: Colors = Colors {
    background: 0xFBFBFC,
    foreground: 0x1F2129,
    cursor: 0x1F2129,
    ansi: [
        0x1C1C1E, 0xC50006, 0x037027, 0x8B5402, 0x015FBD, 0x9429C4, 0x03688F, 0x6E6E73, //
        0x48484A, 0xE41212, 0x06852F, 0x9A6903, 0x0471DD, 0xA740D9, 0x087BA8, 0x8E8E93,
    ],
};

/// `Palette.softDark`, the default.
pub const SOFT_DARK: Colors = Colors {
    background: 0x171B22,
    foreground: 0xD8DEE9,
    cursor: 0xD8DEE9,
    ansi: [
        0x353D4B, 0xE58C91, 0xA3C99C, 0xEBCB8B, 0x8DB4E2, 0xC5A0D8, 0x88C6CA, 0xCBD3DF, //
        0x758298, 0xF0A5AA, 0xB9DBB3, 0xF5DAA2, 0xACCBEE, 0xDBBCE9, 0xA5DBDF, 0xEEF2F8,
    ],
};

/// `Palette.softLight`.
pub const SOFT_LIGHT: Colors = Colors {
    background: 0xF7F8FA,
    foreground: 0x283242,
    cursor: 0x283242,
    ansi: [
        0x283242, 0xA83C48, 0x326C46, 0x805C19, 0x315FA3, 0x78509D, 0x246F78, 0x526074, //
        0x677388, 0xBA4854, 0x397A50, 0x89631B, 0x3B6BB4, 0x865BAB, 0x2C7D86, 0x526074,
    ],
};

/// `Palette.chosen`: what a theme and light or dark add up to.
pub fn colors(theme: Theme, dark: bool) -> &'static Colors {
    match (theme, dark) {
        (Theme::Soft, true) => &SOFT_DARK,
        (Theme::Soft, false) => &SOFT_LIGHT,
        (_, true) => &DARK,
        (_, false) => &LIGHT,
    }
}

impl Colors {
    /// What the far side is told when it asks (`Palette.remoteForm`).
    pub fn remote(&self) -> TerminalPalette {
        let value = |hex: u32| ColorValue {
            red: (hex >> 16) as u8,
            green: (hex >> 8) as u8,
            blue: hex as u8,
        };
        TerminalPalette {
            foreground: value(self.foreground),
            background: value(self.background),
            cursor: value(self.cursor),
            ansi: self.ansi.iter().map(|&hex| value(hex)).collect(),
        }
    }
}

/// `WorkspaceAppearance.defaultOpacity`, as a percentage.
pub const DEFAULT_OPACITY: u8 = 60;
/// The slider's range, as a percentage.
pub const MIN_OPACITY: u8 = 50;
pub const MAX_OPACITY: u8 = 100;

/// A stored opacity, inside the slider's range.
pub fn clamp_opacity(percent: u64) -> u8 {
    percent.clamp(u64::from(MIN_OPACITY), u64::from(MAX_OPACITY)) as u8
}

/// `WorkspaceAppearance.opacity`: how opaque the window's backdrop is.
/// `None` is an opaque window: any theme but Frosted Glass, a full slider,
/// or a system that asks for less transparency or more contrast.
pub fn glass(theme: Theme, percent: u8, opaque_required: bool) -> Option<f32> {
    let percent = clamp_opacity(u64::from(percent));
    (theme == Theme::Frosted && !opaque_required && percent < MAX_OPACITY)
        .then(|| f32::from(percent) / 100.0)
}

/// "System Default" in either face picker.
pub const SYSTEM_FONT: &str = "system";
/// What "System Default" meant for wide characters before it had a name.
const LEGACY_SYSTEM_WIDE: &str = "PingFang SC";
/// Font files larger than this are refused, as the renderer refuses them.
pub const MAX_FONT_BYTES: u64 = 128 * 1024 * 1024;

/// The faces the grid is drawn in, by catalogue id (`TerminalFonts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalFonts {
    pub primary: String,
    pub wide: String,
}

impl Default for TerminalFonts {
    fn default() -> Self {
        Self { primary: SYSTEM_FONT.into(), wide: SYSTEM_FONT.into() }
    }
}

impl TerminalFonts {
    /// A stored choice; an empty one is the system's, and so is the wide
    /// face "System Default" was saved as before it had a name.
    pub fn new(primary: &str, wide: &str) -> Self {
        let chosen = |name: &str| if name.trim().is_empty() { SYSTEM_FONT } else { name }.into();
        let wide = if wide == LEGACY_SYSTEM_WIDE { SYSTEM_FONT } else { wide };
        Self { primary: chosen(primary), wide: chosen(wide) }
    }

    /// The names the renderer takes: empty is its own monospace, and its
    /// own fallback for wide characters.
    pub fn render_names(&self) -> (String, String) {
        let name = |chosen: &str| if chosen == SYSTEM_FONT { "" } else { chosen }.to_owned();
        (name(&self.primary), name(&self.wide))
    }
}

/// Where imported faces are kept: this host's own folder, never iCloud.
pub fn fonts_dir() -> Option<PathBuf> {
    crate::storage::support_dir().map(|dir| dir.join("TerminalFonts"))
}

/// An imported file is stored under its content's digest, so importing it
/// twice keeps one copy.
pub fn stored_font_name(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{hex}.font")
}

/// The imported faces in `dir`. No folder is no faces.
pub fn stored_fonts(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "font") && path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// Copies the faces imported in `from` that `to` does not have yet.
/// Returns how many were copied.
pub fn adopt_fonts(from: &Path, to: &Path) -> std::io::Result<usize> {
    let mut copied = 0;
    for source in stored_fonts(from)? {
        let Some(name) = source.file_name() else { continue };
        let target = to.join(name);
        if target.exists() {
            continue;
        }
        let data = std::fs::read(&source)?;
        crate::storage::write_atomically(&target, &data)?;
        copied += 1;
    }
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_theme_and_the_window_choose_one_palette() {
        assert_eq!(colors(Theme::Soft, true), &SOFT_DARK);
        assert_eq!(colors(Theme::Soft, false), &SOFT_LIGHT);
        assert_eq!(colors(Theme::Classic, true), &DARK);
        // Frosted Glass is the classic colours over glass.
        assert_eq!(colors(Theme::Frosted, false), &LIGHT);
        assert!(Scheme::System.is_dark(true));
        assert!(!Scheme::System.is_dark(false));
        assert!(!Scheme::Light.is_dark(true));
        assert!(Scheme::Dark.is_dark(false));
        assert_eq!(Scheme::System.forced(), None);
    }

    #[test]
    fn stored_names_roundtrip_and_unknown_ones_fall_back() {
        for scheme in Scheme::ALL {
            assert_eq!(Scheme::parse(scheme.stored()), scheme);
        }
        for theme in Theme::ALL {
            assert_eq!(Theme::parse(theme.stored()), theme);
        }
        assert_eq!(Scheme::parse("sepia"), Scheme::System);
        assert_eq!(Theme::parse("neon"), Theme::Soft);
        assert_eq!(Theme::Frosted.label(), "Frosted Glass");
    }

    #[test]
    fn the_far_side_is_told_the_drawn_colours_as_bytes() {
        let told = SOFT_DARK.remote();
        assert_eq!(told.background, ColorValue { red: 0x17, green: 0x1B, blue: 0x22 });
        assert_eq!(told.foreground, ColorValue { red: 0xD8, green: 0xDE, blue: 0xE9 });
        assert_eq!(told.ansi.len(), 16);
        assert_eq!(told.ansi[15], ColorValue { red: 0xEE, green: 0xF2, blue: 0xF8 });
    }

    #[test]
    fn only_frosted_glass_is_see_through_and_accessibility_wins() {
        assert_eq!(glass(Theme::Frosted, 60, false), Some(0.6));
        assert_eq!(glass(Theme::Frosted, 10, false), Some(0.5));
        assert_eq!(glass(Theme::Frosted, 100, false), None);
        assert_eq!(glass(Theme::Frosted, 60, true), None);
        assert_eq!(glass(Theme::Soft, 60, false), None);
        assert_eq!(clamp_opacity(250), 100);
    }

    #[test]
    fn the_system_faces_are_the_renderers_own() {
        assert_eq!(TerminalFonts::default().render_names(), (String::new(), String::new()));
        let legacy = TerminalFonts::new("Menlo-Regular", "PingFang SC");
        assert_eq!(legacy.render_names(), ("Menlo-Regular".into(), String::new()));
        assert_eq!(legacy.wide, SYSTEM_FONT);
        assert_eq!(TerminalFonts::new(" ", ""), TerminalFonts::default());
        let chosen = TerminalFonts::new("abc:0", "Heiti SC");
        assert_eq!(chosen.render_names(), ("abc:0".into(), "Heiti SC".into()));
    }

    #[test]
    fn imported_faces_are_kept_once_by_content_and_carried_over() {
        let root = std::env::temp_dir().join(format!("tether-fonts-{}", uuid::Uuid::new_v4()));
        let (from, to) = (root.join("from"), root.join("to"));
        assert!(stored_fonts(&from).unwrap().is_empty());
        let name = stored_font_name(b"face");
        assert_eq!(name, stored_font_name(b"face"));
        assert_ne!(name, stored_font_name(b"other"));
        assert!(name.ends_with(".font") && name.len() == 64 + 5);
        crate::storage::write_atomically(&from.join(&name), b"face").unwrap();
        crate::storage::write_atomically(&from.join("notes.txt"), b"x").unwrap();
        assert_eq!(adopt_fonts(&from, &to).unwrap(), 1);
        assert_eq!(adopt_fonts(&from, &to).unwrap(), 0);
        assert_eq!(stored_fonts(&to).unwrap(), vec![to.join(&name)]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
