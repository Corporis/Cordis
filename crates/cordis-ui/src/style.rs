//! The one style sheet: every value a theme can vary, as data.
//!
//! A [`Style`] is what a theme is — the chrome's roles, the terminal's
//! colours, the glass and the corners. The host names its built-in themes
//! as `Style` values and lays a person's own overrides over them; nothing
//! else decides a colour. Everything painted is derived from it by pure
//! functions: the chrome's [`Ink`] ([`Style::ink`]), Settings' ink
//! ([`SettingsInk::on_chrome`]), and the [`Tokens`] all of it travels in.
//!
//! [`PlatformStyle`] supplies defaults and material rules. Shared layout
//! metrics and hit targets remain in [`crate::Chrome`].

use crate::Chrome;
use crate::ink::{GLASS_VEIL, Ink, SettingsInk};

/// A terminal's palette as `0xRRGGBB` sRGB: the sixteen ANSI colours are
/// eight normal, then eight bright.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalColors {
    pub background: u32,
    pub foreground: u32,
    pub cursor: u32,
    pub ansi: [u32; 16],
}

/// The corners a theme draws with, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Radii {
    /// What floats over the window: a menu, a dialog, the host picker, a note.
    pub popover: f32,
    /// A push button, a pop-up and a text field.
    pub control: f32,
    /// A list row, a tab's chip, an icon button's wash.
    pub row: f32,
}

impl Radii {
    pub const DEFAULT: Self = Self {
        popover: Chrome::POPOVER_RADIUS,
        control: Chrome::CONTROL_RADIUS,
        row: Chrome::ROW_RADIUS,
    };
}

impl Default for Radii {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Desktop defaults, independent of titlebar geometry and input handling.
/// Apply these before user overrides. Native window capabilities (e.g.
/// whether transparency is available) remain the host's decision.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlatformStyle {
    pub radius: Radii,
    pub accent: u32,
    pub tab_strip_wash: f32,
    pub tab_dark_glyph: u32,
    pub tab_hover: f32,
    /// Minimum bar and selected-title opacity over a shared backdrop.
    /// Without this the selected tab paints its own surface.
    pub backdrop: Option<(f32, f32)>,
    /// Draw a leading marker for keyboard selection on glass.
    pub selection_marker: bool,
    pub sidebar_radius: f32,
    pub tinted_badges: bool,
}

impl PlatformStyle {
    pub const APPLE: Self = Self {
        radius: Radii::DEFAULT,
        accent: crate::ink::system::ACCENT,
        tab_strip_wash: Chrome::TAB_STRIP_WASH,
        tab_dark_glyph: 0x85BCF7,
        tab_hover: 0.075,
        backdrop: None,
        selection_marker: false,
        sidebar_radius: 8.0,
        tinted_badges: true,
    };
    pub const FLUENT: Self = Self {
        radius: Radii { popover: 8.0, control: 4.0, row: 4.0 },
        accent: 0x0067C0,
        tab_strip_wash: 0.06,
        tab_dark_glyph: 0x85BCF7,
        tab_hover: 0.075,
        backdrop: Some((0.77, 0.66)),
        selection_marker: true,
        sidebar_radius: 4.0,
        tinted_badges: false,
    };
    pub const NATIVE: Self = if cfg!(windows) { Self::FLUENT } else { Self::APPLE };
}

impl Default for PlatformStyle {
    fn default() -> Self {
        Self::NATIVE
    }
}

/// Every value a theme can vary.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub platform: PlatformStyle,
    /// Whether this is a dark face.
    pub dark: bool,
    /// The chrome's roles ([`Ink`]): the chrome sits on
    /// [`TerminalColors::background`], so the window is one colour.
    pub text: u32,
    pub subtle: u32,
    pub separator: u32,
    pub accent: u32,
    pub presence: u32,
    pub warning: u32,
    pub danger: u32,
    pub text_alpha: f32,
    pub subtle_alpha: f32,
    pub separator_alpha: f32,
    pub terminal: TerminalColors,
    /// The terminal's selection and a hovered link; `None` is the accent.
    pub selection: Option<u32>,
    /// The window's opacity when it is see-through glass; `None` is opaque.
    pub glass: Option<f32>,
    /// How much white a card in a glass window lays over its blur.
    pub veil: f32,
    pub radius: Radii,
}

impl Style {
    /// `terminal` under the system's chrome roles, light or dark, over
    /// `glass` when the window is see-through.
    pub fn new(dark: bool, terminal: TerminalColors, glass: Option<f32>) -> Self {
        let roles = Ink::for_dark(dark);
        Self {
            platform: PlatformStyle::NATIVE,
            dark,
            text: roles.text,
            subtle: roles.subtle,
            separator: roles.separator,
            accent: roles.accent,
            presence: roles.presence,
            warning: roles.warning,
            danger: roles.danger,
            text_alpha: roles.text_alpha,
            subtle_alpha: roles.subtle_alpha,
            separator_alpha: roles.separator_alpha,
            terminal,
            selection: None,
            glass,
            veil: if dark { GLASS_VEIL.0 } else { GLASS_VEIL.1 },
            radius: roles.radius,
        }
    }

    /// Select the platform on a built-in theme, before applying style.json.
    pub fn with_platform(self, platform: PlatformStyle) -> Self {
        Self { platform, radius: platform.radius, accent: platform.accent, ..self }
    }

    /// With no theme chosen yet: the system's window colour, its text the
    /// terminal's every colour.
    pub fn system(dark: bool) -> Self {
        let roles = Ink::for_dark(dark);
        let terminal = TerminalColors {
            background: roles.surface,
            foreground: roles.text,
            cursor: roles.text,
            ansi: [roles.text; 16],
        };
        Self::new(dark, terminal, None)
    }

    /// The chrome's ink: these roles on the terminal's background.
    pub fn ink(&self) -> Ink {
        Ink {
            text: self.text,
            subtle: self.subtle,
            separator: self.separator,
            accent: self.accent,
            surface: self.terminal.background,
            presence: self.presence,
            warning: self.warning,
            danger: self.danger,
            text_alpha: self.text_alpha,
            subtle_alpha: self.subtle_alpha,
            separator_alpha: self.separator_alpha,
            radius: self.radius,
            contrast: None,
        }
    }

    /// The terminal's selection colour.
    pub fn selection(&self) -> u32 {
        self.selection.unwrap_or(self.accent)
    }
}

/// Everything the app draws with, resolved once from one [`Style`]: the
/// chrome's ink (a contrast theme's when the system asks), Settings' ink
/// from it, light or dark, and the glass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub style: Style,
    pub chrome: Ink,
    pub settings: SettingsInk,
    /// Whether the chosen appearance is dark.
    pub dark: bool,
    /// The window's opacity when it is see-through glass.
    pub glass: Option<f32>,
}

impl Tokens {
    /// The tokens of `style`. A system `contrast` theme's chrome wins over
    /// its colours, keeping its corners; `opaque` that the system asks for
    /// no transparency.
    pub fn resolve(style: Style, contrast: Option<Ink>, opaque: bool) -> Self {
        let glass = style.glass.filter(|_| !opaque);
        let style = Style { glass, ..style };
        let chrome =
            contrast.map_or_else(|| style.ink(), |ink| Ink { radius: style.radius, ..ink });
        Self {
            style,
            chrome,
            settings: SettingsInk::on_chrome(chrome, glass, style.veil, opaque),
            dark: style.dark,
            glass,
        }
    }

    /// With nothing chosen yet: the system's roles, light or dark.
    pub fn plain(dark: bool) -> Self {
        Self::resolve(Style::system(dark), None, false)
    }

    /// The chrome's ink as the workspace's bars and their floating panels
    /// draw it: over Windows glass its text is lifted, to stay legible as
    /// the tint fades.
    pub fn panel(&self) -> Ink {
        match (self.style.platform.backdrop, self.glass) {
            (Some(_), Some(opacity)) => self.chrome.over_windows_glass(opacity),
            _ => self.chrome,
        }
    }

    /// Extra surface opacity over the existing window tint. Contrast
    /// colours are already final. Never divide by zero on opaque glass.
    fn tint(&self, opacity: f32, minimum: f32) -> f32 {
        if self.chrome.contrast.is_none() && opacity < minimum && opacity < 1.0 {
            (minimum - opacity) / (1.0 - opacity)
        } else {
            0.0
        }
    }

    pub fn bar_alpha(&self) -> f32 {
        match (self.glass, self.style.platform.backdrop) {
            (None, _) => 1.0,
            (Some(_), None) => 0.0,
            (Some(opacity), Some((bar, _))) => self.tint(opacity, bar),
        }
    }

    /// None means the tab owns its surface, even if it is translucent.
    pub fn tab_backdrop_alpha(&self) -> Option<f32> {
        let (_, title) = self.style.platform.backdrop?;
        Some(self.tint(self.glass?, title))
    }

    /// What the terminal's cells are drawn in: the theme's colours, or a
    /// contrast theme's surface, text and accent over them.
    pub fn terminal(&self) -> TerminalColors {
        let theme = self.style.terminal;
        match self.chrome.contrast {
            Some(_) => TerminalColors {
                background: self.chrome.surface,
                foreground: self.chrome.text,
                cursor: self.chrome.accent,
                ..theme
            },
            None => theme,
        }
    }

    /// The terminal's selection and hovered link: the style's, or a
    /// contrast theme's accent.
    pub fn selection(&self) -> u32 {
        if self.chrome.contrast.is_some() { self.chrome.accent } else { self.style.selection() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Contrast;
    use crate::ink::system;

    fn sample(dark: bool) -> Style {
        let terminal = TerminalColors {
            background: if dark { 0x12141A } else { 0xFBFBFC },
            foreground: 0x808080,
            cursor: 0x808080,
            ansi: [0x404040; 16],
        };
        Style::new(dark, terminal, None)
    }

    #[test]
    fn the_chrome_sits_on_the_terminals_background_in_the_styles_roles() {
        let style = Style {
            accent: 0xFF8800,
            radius: Radii { popover: 3.0, ..Radii::DEFAULT },
            ..sample(true)
        };
        let ink = style.ink();
        assert_eq!(ink.surface, 0x12141A);
        assert_eq!(ink.accent, 0xFF8800);
        assert_eq!(ink.radius.popover, 3.0);
        assert_eq!(style.selection(), 0xFF8800, "the selection follows the accent");
        assert_eq!(Style { selection: Some(0x00FF00), ..style }.selection(), 0x00FF00);
        assert_eq!(Tokens::resolve(style, None, false).settings.chrome.accent, 0xFF8800);
    }

    #[test]
    fn an_opaque_system_drops_the_glass_and_a_contrast_theme_keeps_the_corners() {
        let glass = Style { glass: Some(0.6), ..sample(true) };
        assert_eq!(Tokens::resolve(glass, None, false).glass, Some(0.6));
        assert_eq!(Tokens::resolve(glass, None, true).glass, None);

        let colors = Contrast { selection: 0xD6F550, selected_text: 0x201000, disabled: 0xBBBBBB };
        let contrast = Ink { contrast: Some(colors), surface: 0x0A1420, ..Ink::for_dark(true) };
        let rounded = Style { radius: Radii { row: 9.0, ..Radii::DEFAULT }, ..glass };
        let tokens = Tokens::resolve(rounded, Some(contrast), false);
        assert_eq!(tokens.chrome.surface, 0x0A1420);
        assert_eq!(tokens.chrome.radius.row, 9.0);
        assert_eq!(tokens.terminal().background, 0x0A1420);
        assert_eq!(tokens.selection(), contrast.accent);
    }

    #[test]
    fn the_veil_is_the_faces() {
        assert_eq!(sample(true).veil, GLASS_VEIL.0);
        assert_eq!(sample(false).veil, GLASS_VEIL.1);
        assert_eq!(Tokens::plain(true).chrome.surface, system::WINDOW_DARK);
    }
}
