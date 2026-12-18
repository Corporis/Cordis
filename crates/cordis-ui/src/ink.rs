//! The colours every surface is drawn in, as data: one token set the host
//! resolves from its appearance settings and hands to whatever paints.
//!
//! [`Ink`] is the chrome's roles — text, separators, the accent, the
//! surface — and [`SettingsInk`] what a form needs beyond them, derived from
//! the same ink, so a theme that moves the chrome moves Settings with it.
//! Both are derived from the one [`Style`](crate::style::Style) and travel
//! in its [`Tokens`]. The named colours a theme does not decide — the
//! system's tints, white over the accent — are in [`system`], and nowhere
//! else.

use crate::Tone;
pub use crate::style::Tokens;
use crate::style::{PlatformStyle, Radii};

/// Colours no theme decides: the system's own tints, as `NSColor`'s
/// system colours draw them, and the plain ends of the scale.
pub mod system {
    pub const WHITE: u32 = 0xFFFFFF;
    pub const BLACK: u32 = 0x000000;
    /// `controlAccentColor`'s default: what is chosen, before a theme says.
    pub const ACCENT: u32 = 0x007AFF;
    /// `systemBlue`, `systemRed`, `systemOrange`, `systemGreen` in dark.
    pub const BLUE: u32 = 0x0A84FF;
    pub const RED: u32 = 0xFF453A;
    pub const ORANGE: u32 = 0xFF9F0A;
    pub const GREEN: u32 = 0x30D158;
    /// The same tints as a light face draws them, legible on white.
    pub const RED_ON_LIGHT: u32 = 0xBB211B;
    pub const ORANGE_ON_LIGHT: u32 = 0x9A5500;
    pub const GREEN_ON_LIGHT: u32 = 0x20823B;
    /// `systemGray`, `systemIndigo`, `systemTeal`, `systemPurple`: the
    /// Settings sidebar's badges.
    pub const GRAY: u32 = 0x8E8E93;
    pub const INDIGO: u32 = 0x5E5CE6;
    pub const TEAL: u32 = 0x40C8E0;
    pub const PURPLE: u32 = 0xBF5AF2;
    /// `windowBackgroundColor` in dark and light: the surface before a
    /// theme gives one.
    pub const WINDOW_DARK: u32 = 0x1E1E1E;
    pub const WINDOW_LIGHT: u32 = 0xF5F5F7;
    /// Windows' caption close button, under the pointer and pressed.
    pub const CLOSE_HOVER: u32 = 0xC42B1C;
    pub const CLOSE_PRESSED: u32 = 0xA92418;
}

/// The chrome's roles and corners, as a [`Style`](crate::style::Style)
/// resolves them: a workspace's chrome sits on its theme's background, so
/// bars, menus, dialogs and Settings are the terminal's colours rather than
/// the system's grey.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub text: u32,
    pub subtle: u32,
    pub separator: u32,
    pub accent: u32,
    pub surface: u32,
    pub presence: u32,
    /// `Theme.warning`: a terminal that is down.
    pub warning: u32,
    /// `Theme.danger`: what failed, and a destructive verb.
    pub danger: u32,
    pub text_alpha: f32,
    pub subtle_alpha: f32,
    pub separator_alpha: f32,
    /// The style's corners, so whatever paints with this ink rounds alike.
    pub radius: Radii,
    /// Selection and disabled colours supplied by a system contrast theme.
    pub contrast: Option<Contrast>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contrast {
    pub selection: u32,
    pub selected_text: u32,
    pub disabled: u32,
}

/// Text over [`Ink::highlight`]'s accent.
const ON_ACCENT: u32 = system::WHITE;

impl Ink {
    /// Shared chrome roles, light or dark, on the system's window colour.
    pub fn for_dark(dark: bool) -> Self {
        let foreground = if dark { system::WHITE } else { system::BLACK };
        Self {
            text: foreground,
            subtle: foreground,
            separator: foreground,
            accent: PlatformStyle::NATIVE.accent,
            surface: if dark { system::WINDOW_DARK } else { system::WINDOW_LIGHT },
            presence: if dark { system::GREEN } else { system::GREEN_ON_LIGHT },
            warning: if dark { system::ORANGE } else { system::ORANGE_ON_LIGHT },
            danger: if dark { system::RED } else { system::RED_ON_LIGHT },
            text_alpha: 0.85,
            subtle_alpha: if dark { 0.55 } else { 0.62 },
            separator_alpha: 0.10,
            radius: PlatformStyle::NATIVE.radius,
            contrast: None,
        }
    }

    /// The same roles drawn on `surface`: a theme's background.
    pub fn on(self, surface: u32) -> Self {
        Self { surface, ..self }
    }

    /// Keep foregrounds legible as the tint over Windows glass fades.
    pub fn over_windows_glass(mut self, opacity: f32) -> Self {
        if self.contrast.is_none() {
            let lift = ((1.0 - opacity) * 2.0).clamp(0.0, 1.0);
            self.text_alpha += (1.0 - self.text_alpha) * 0.8 * lift;
            self.subtle_alpha += (1.0 - self.subtle_alpha) * 0.6 * lift;
        }
        self
    }

    /// The fill of what is chosen — a menu's highlighted row, Return's
    /// button, a switch that is on — and the text over it: the accent and
    /// white, or a contrast theme's selection.
    pub fn highlight(&self) -> (u32, u32) {
        self.contrast
            .map_or((self.accent, ON_ACCENT), |colors| (colors.selection, colors.selected_text))
    }

    /// A tone's colour and opacity: secondary, green, orange and red.
    pub fn tone(&self, tone: Tone) -> (u32, f32) {
        match tone {
            Tone::Secondary => (self.subtle, self.subtle_alpha),
            Tone::Success => (self.presence, 1.0),
            Tone::Warning => (self.warning, 1.0),
            Tone::Danger => (self.danger, 1.0),
        }
    }

    /// Whether this ink is drawn on a dark face.
    pub fn is_dark(&self) -> bool {
        is_dark_surface(self.surface)
    }
}

/// The colours a form needs beyond the chrome's [`Ink`]: Settings' window,
/// its groups and controls. [`SettingsInk::on_chrome`] derives them from
/// the chrome's own ink.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SettingsInk {
    pub chrome: Ink,
    /// `Theme.window`: behind the form, and inside a text field.
    pub window: u32,
    /// How opaque the form's ground is: under 1 over glass, where the
    /// window's blur shows through as it does through the workspace.
    pub window_alpha: f32,
    /// A group's fill, and its opacity: a veil over glass.
    pub group: u32,
    pub group_alpha: f32,
    /// The selected sidebar row's fill, and its opacity.
    pub selection: u32,
    pub selection_alpha: f32,
    /// A push button's and a pop-up's fill.
    pub control: u32,
    pub control_alpha: f32,
    /// How much of [`Self::window`] lies over the sidebar's material: what
    /// the system's sidebar material tints, so the desktop shows only
    /// faintly and the two columns read as one window. 1 when the system
    /// asks for no transparency.
    pub sidebar_alpha: f32,
}

/// How much white a card in a glass window lays over the window's own
/// blurred material, dark face then light: enough to read as a sheet of
/// glass raised off it, not a second tint stacked on the first.
pub const GLASS_VEIL: (f32, f32) = (0.08, 0.45);

/// The sidebar material's tint, as `NSVisualEffectView.Material.sidebar`
/// draws it: dark enough that a bright desktop shows only as a hint.
pub const SIDEBAR_TINT: (f32, f32) = (0.78, 0.7);

/// How far each of Settings' fills sits from the chrome's surface toward
/// its text, dark face then light: a group, a control, a separator.
const GROUP_LIFT_DARK: f32 = 0.05;
const CONTROL_LIFT: (f32, f32) = (0.10, 0.09);
const SEPARATOR_LIFT: (f32, f32) = (0.13, 0.13);
/// A light form's ground is a shade under the theme's background, and its
/// groups nearly white, as a light Mac window lays its groups out.
const WINDOW_SHADE_LIGHT: f32 = 0.035;
const GROUP_WHITEN_LIGHT: f32 = 0.8;
/// Over glass a control and a separator are the text's colour, this faint.
const GLASS_CONTROL: (f32, f32) = (0.10, 0.06);
const GLASS_SEPARATOR: f32 = 0.12;
/// The selected sidebar row's wash of the text's colour.
const SELECTION_ALPHA: f32 = 0.10;

impl SettingsInk {
    /// Settings drawn from the chrome's ink: the theme's background is its
    /// window, and its groups, controls and separators are that background
    /// lifted toward the text. `glass` is the window's opacity when it is
    /// see-through, and `veil` how much white a group lays over it;
    /// `opaque` that the system asks for no transparency.
    pub fn on_chrome(chrome: Ink, glass: Option<f32>, veil: f32, opaque: bool) -> Self {
        if chrome.contrast.is_some() {
            return Self::contrast(chrome);
        }
        let dark = chrome.is_dark();
        let pick = |(on_dark, on_light): (f32, f32)| if dark { on_dark } else { on_light };
        let toward_text = |amount: f32| mix(chrome.surface, chrome.text, amount);
        let window = if dark { chrome.surface } else { toward_text(WINDOW_SHADE_LIGHT) };
        let group = if dark {
            toward_text(GROUP_LIFT_DARK)
        } else {
            mix(chrome.surface, system::WHITE, GROUP_WHITEN_LIGHT)
        };
        let tint = if opaque { 1.0 } else { pick(SIDEBAR_TINT) };
        let solid = Self {
            chrome: Ink {
                separator: toward_text(pick(SEPARATOR_LIFT)),
                separator_alpha: 1.0,
                ..chrome
            },
            window,
            window_alpha: 1.0,
            group,
            group_alpha: 1.0,
            selection: chrome.text,
            selection_alpha: SELECTION_ALPHA,
            control: toward_text(pick(CONTROL_LIFT)),
            control_alpha: 1.0,
            sidebar_alpha: tint,
        };
        match glass.filter(|_| !opaque) {
            None => solid,
            // Glass: the form is the theme's tint over the blur, as the
            // workspace is, and its groups a veil, as its popovers are.
            Some(opacity) => Self {
                chrome: Ink { separator: chrome.text, separator_alpha: GLASS_SEPARATOR, ..chrome },
                window: chrome.surface,
                window_alpha: opacity,
                group: system::WHITE,
                group_alpha: veil,
                control: chrome.text,
                control_alpha: pick(GLASS_CONTROL),
                sidebar_alpha: tint.min(opacity),
                ..solid
            },
        }
    }

    /// A system contrast theme's Settings: opaque surfaces, and its selection.
    pub fn contrast(chrome: Ink) -> Self {
        Self {
            chrome,
            window: chrome.surface,
            window_alpha: 1.0,
            group: chrome.surface,
            group_alpha: 1.0,
            selection: chrome.contrast.map_or(chrome.accent, |colors| colors.selection),
            selection_alpha: 1.0,
            control: chrome.surface,
            control_alpha: 1.0,
            sidebar_alpha: 1.0,
        }
    }
}

/// `a` moved toward `b` by `amount` (0 is `a`, 1 is `b`), per channel.
pub fn mix(a: u32, b: u32, amount: f32) -> u32 {
    let amount = amount.clamp(0.0, 1.0);
    let channel = |shift: u32| {
        let from = f32::from(((a >> shift) & 0xFF) as u8);
        let to = f32::from(((b >> shift) & 0xFF) as u8);
        (from + (to - from) * amount).round() as u32
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

/// Whether `surface` is a dark face's: its luminance under half.
pub fn is_dark_surface(surface: u32) -> bool {
    let channel = |shift: u32| f32::from(((surface >> shift) & 0xFF) as u8) / 255.0;
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0) < 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixing_moves_each_channel_toward_the_other_colour() {
        assert_eq!(mix(0x000000, 0xFFFFFF, 0.0), 0x000000);
        assert_eq!(mix(0x000000, 0xFFFFFF, 1.0), 0xFFFFFF);
        assert_eq!(mix(0x102030, 0x102030, 0.5), 0x102030);
        assert_eq!(mix(0x000000, 0xFF8000, 0.5), 0x804000);
        assert_eq!(mix(0x000000, 0xFFFFFF, 7.0), 0xFFFFFF);
    }

    #[test]
    fn settings_derive_from_the_surface_they_are_given() {
        let dark =
            SettingsInk::on_chrome(Ink::for_dark(true).on(0x12141A), None, GLASS_VEIL.0, false);
        assert_eq!(dark.window, 0x12141A);
        assert!(dark.group > dark.window && dark.control > dark.group);
        assert!(dark.chrome.separator > dark.control);
        assert_eq!((dark.window_alpha, dark.group_alpha), (1.0, 1.0));
        assert_eq!(dark.sidebar_alpha, SIDEBAR_TINT.0);

        let light =
            SettingsInk::on_chrome(Ink::for_dark(false).on(0xFBFBFC), None, GLASS_VEIL.1, false);
        assert!(light.window < 0xFBFBFC, "a light form's ground is a shade under the theme");
        assert!(light.group > 0xFBFBFC, "and its groups whiter than it");
        assert!(light.control < light.window);

        let other =
            SettingsInk::on_chrome(Ink::for_dark(true).on(0x171B22), None, GLASS_VEIL.0, false);
        assert_ne!(other.group, dark.group, "another background, another form");
    }

    #[test]
    fn over_glass_the_form_lets_the_blur_through_and_its_groups_are_a_veil() {
        let chrome = Ink::for_dark(true).on(0x12141A);
        let glass = SettingsInk::on_chrome(chrome, Some(0.6), GLASS_VEIL.0, false);
        assert_eq!((glass.window, glass.window_alpha), (0x12141A, 0.6));
        assert_eq!((glass.group, glass.group_alpha), (system::WHITE, GLASS_VEIL.0));
        assert_eq!(glass.sidebar_alpha, 0.6);
        // A system that asks for an opaque window gets one.
        let opaque = SettingsInk::on_chrome(chrome, Some(0.6), GLASS_VEIL.0, true);
        assert_eq!((opaque.window_alpha, opaque.sidebar_alpha), (1.0, 1.0));
    }

    #[test]
    fn a_contrast_theme_wins_over_the_derivation() {
        let colors = Contrast { selection: 0xD6F550, selected_text: 0x201000, disabled: 0xBBBBBB };
        let chrome = Ink { contrast: Some(colors), surface: 0x0A1420, ..Ink::for_dark(true) };
        let settings = SettingsInk::on_chrome(chrome, Some(0.6), GLASS_VEIL.0, false);
        assert_eq!(settings, SettingsInk::contrast(chrome));
        assert_eq!(
            (settings.window, settings.group, settings.control),
            (0x0A1420, 0x0A1420, 0x0A1420)
        );
        assert_eq!(settings.selection, colors.selection);
        assert_eq!((settings.sidebar_alpha, settings.window_alpha), (1.0, 1.0));
    }

    #[test]
    fn the_highlight_is_the_accent_unless_a_contrast_theme_says() {
        let ink = Ink::for_dark(true);
        assert_eq!(ink.highlight(), (PlatformStyle::NATIVE.accent, system::WHITE));
        let colors = Contrast { selection: 0x00FFFF, selected_text: 0x000000, disabled: 0x3FF23F };
        assert_eq!(Ink { contrast: Some(colors), ..ink }.highlight(), (0x00FFFF, 0x000000));
        assert!(Ink::for_dark(true).is_dark());
        assert!(!Ink::for_dark(false).is_dark());
    }
}
