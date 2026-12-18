//! One appearance, one style, one token set. Settings ▸ Appearance — the
//! theme, light or dark, and Frosted Glass's opacity — picks a built-in
//! [`Style`] (`appearance::style`); the person's `style.json`
//! (`user_style`) is laid over it; what the system says decides the rest.
//! Everything the app draws — the workspace's chrome, its menus and
//! dialogs, the inspector, Settings, and the terminal's cells — is derived
//! from the result (`cordis_ui::style`).

use cordis_ui::{Ink, PlatformStyle, Style, Tokens};

use crate::appearance;
use crate::quick::TerminalAppearance;
use crate::user_style::UserStyle;

/// What the system says about how a window may be drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct System {
    pub platform: PlatformStyle,
    /// Whether the system draws its windows dark.
    pub dark: bool,
    /// A contrast theme's chrome (Increase Contrast, a Windows contrast
    /// theme): it wins over any theme.
    pub contrast: Option<Ink>,
    /// The system asks for no transparency.
    pub opaque: bool,
    /// Whether this platform draws glass at all.
    pub glass: bool,
}

/// The style `terminal` draws in on `system`: the chosen theme, light or
/// dark as Settings chose or the system is, at Frosted Glass's opacity,
/// with `user`'s file over it.
pub fn style(terminal: &TerminalAppearance, system: &System, user: Option<&UserStyle>) -> Style {
    let dark = terminal.scheme.is_dark(system.dark);
    let glass = appearance::glass(terminal.theme, terminal.opacity, system.opaque || !system.glass);
    let theme = appearance::style(terminal.theme, dark, glass).with_platform(system.platform);
    user.map_or(theme, |user| user.apply(theme))
}

/// The tokens [`style`] resolves to: a contrast theme's chrome wins over
/// it, and Settings is derived from the chrome.
pub fn resolve(terminal: &TerminalAppearance, system: &System, user: Option<&UserStyle>) -> Tokens {
    Tokens::resolve(style(terminal, system, user), system.contrast, system.opaque)
}

#[cfg(test)]
mod tests {
    use cordis_ui::Contrast;

    use super::*;
    use crate::appearance::{DARK, LIGHT, SOFT_DARK, SOFT_LIGHT, Scheme, Theme};

    const GLASS: System = System {
        platform: PlatformStyle::NATIVE,
        dark: false,
        contrast: None,
        opaque: false,
        glass: true,
    };

    fn look(theme: Theme, scheme: Scheme) -> TerminalAppearance {
        TerminalAppearance { theme, scheme, ..TerminalAppearance::default() }
    }

    #[test]
    fn every_theme_and_scheme_draws_the_chrome_and_settings_on_its_background() {
        let expected = [
            (Theme::Classic, false, LIGHT.background),
            (Theme::Classic, true, DARK.background),
            (Theme::Soft, false, SOFT_LIGHT.background),
            (Theme::Soft, true, SOFT_DARK.background),
            (Theme::Frosted, false, LIGHT.background),
            (Theme::Frosted, true, DARK.background),
        ];
        for (theme, dark, background) in expected {
            for system_dark in [false, true] {
                let scheme = if dark { Scheme::Dark } else { Scheme::Light };
                let system = System { dark: system_dark, ..GLASS };
                let tokens = resolve(&look(theme, scheme), &system, None);
                assert_eq!(tokens.dark, dark, "{theme:?} {scheme:?}: Settings' choice wins");
                assert_eq!(tokens.chrome.surface, background, "{theme:?} {scheme:?}");
                assert_eq!(tokens.chrome.text, Ink::for_dark(dark).text);
                assert_eq!(tokens.settings.chrome.surface, background);
                let window = tokens.settings.window;
                if theme == Theme::Frosted {
                    assert_eq!((window, tokens.glass), (background, Some(0.6)));
                    assert_eq!(tokens.settings.window_alpha, 0.6);
                    assert!(tokens.settings.group_alpha < 1.0, "groups are a veil");
                } else {
                    assert_eq!(tokens.glass, None);
                    assert_eq!(tokens.settings.window_alpha, 1.0);
                    assert_eq!(window == background, dark, "a light form is a shade under");
                }
            }
        }
    }

    #[test]
    fn platform_is_a_default_below_user_overrides_and_system_requirements() {
        let terminal = look(Theme::Frosted, Scheme::Dark);
        let apple = System { platform: PlatformStyle::APPLE, ..GLASS };
        let fluent = System { platform: PlatformStyle::FLUENT, ..GLASS };
        let a = resolve(&terminal, &apple, None);
        let f = resolve(&terminal, &fluent, None);
        assert_eq!(a.terminal(), f.terminal());
        assert_ne!(a.chrome.accent, f.chrome.accent);
        assert_eq!(a.tab_backdrop_alpha(), None);
        assert!(f.tab_backdrop_alpha().unwrap() > 0.0);
        let (user, issues) =
            crate::user_style::parse(r##"{ "accent": "#DD5500", "radius": { "row": 7 } }"##)
                .unwrap();
        assert!(issues.is_empty());
        for system in [apple, fluent] {
            let opaque = resolve(&terminal, &System { opaque: true, ..system }, Some(&user));
            assert_eq!(opaque.chrome.accent, 0xDD5500);
            assert_eq!(opaque.settings.chrome.radius.row, 7.0);
            assert_eq!(opaque.chrome.radius.control, system.platform.radius.control);
            assert_eq!(opaque.bar_alpha(), 1.0);
            assert_eq!(opaque.tab_backdrop_alpha(), None);
        }
    }

    #[test]
    fn system_follows_the_window() {
        let soft = look(Theme::Soft, Scheme::System);
        let dark = resolve(&soft, &System { dark: true, ..GLASS }, None);
        let light = resolve(&soft, &System { dark: false, ..GLASS }, None);
        assert!(dark.dark && !light.dark);
        assert_eq!(dark.chrome.surface, SOFT_DARK.background);
        assert_eq!(light.chrome.surface, SOFT_LIGHT.background);
    }

    #[test]
    fn settings_derive_from_the_theme_soft_is_not_classic() {
        for scheme in [Scheme::Light, Scheme::Dark] {
            let soft = resolve(&look(Theme::Soft, scheme), &GLASS, None).settings;
            let classic = resolve(&look(Theme::Classic, scheme), &GLASS, None).settings;
            assert_ne!(soft.window, classic.window, "{scheme:?}");
            assert_ne!(soft.group, classic.group, "{scheme:?}");
            assert_ne!(soft.control, classic.control, "{scheme:?}");
            assert_ne!(soft.chrome.separator, classic.chrome.separator, "{scheme:?}");
        }
    }

    #[test]
    fn a_contrast_theme_wins_and_an_opaque_system_has_no_glass() {
        let colors = Contrast { selection: 0xD6F550, selected_text: 0x201000, disabled: 0xBBBBBB };
        let contrast = Ink { contrast: Some(colors), surface: 0x0A1420, ..Ink::for_dark(true) };
        let system = System { contrast: Some(contrast), ..GLASS };
        let tokens = resolve(&look(Theme::Soft, Scheme::Light), &system, None);
        assert_eq!(tokens.chrome, contrast);
        assert_eq!(tokens.settings, cordis_ui::SettingsInk::contrast(contrast));

        let frosted = look(Theme::Frosted, Scheme::Dark);
        assert_eq!(resolve(&frosted, &System { opaque: true, ..GLASS }, None).glass, None);
        assert_eq!(resolve(&frosted, &System { glass: false, ..GLASS }, None).glass, None);
        let opaque = resolve(&frosted, &System { opaque: true, ..GLASS }, None).settings;
        assert_eq!((opaque.window_alpha, opaque.sidebar_alpha), (1.0, 1.0));
    }

    #[test]
    fn the_users_file_moves_every_derived_ink_and_contrast_still_wins() {
        let (user, issues) = crate::user_style::parse(
            r##"{ "accent": "#FF8800", "dark": { "background": "#101418" } }"##,
        )
        .unwrap();
        assert!(issues.is_empty());
        let classic = look(Theme::Classic, Scheme::Dark);
        let tokens = resolve(&classic, &GLASS, Some(&user));
        assert_eq!(tokens.chrome.accent, 0xFF8800);
        assert_eq!(tokens.chrome.surface, 0x101418);
        assert_eq!(tokens.settings.window, 0x101418);
        assert_eq!(tokens.terminal().background, 0x101418);
        assert_eq!(tokens.selection(), 0xFF8800);
        let plain = resolve(&classic, &GLASS, None);
        assert_ne!(tokens.settings.group, plain.settings.group, "Settings follows");
        let light = resolve(&look(Theme::Classic, Scheme::Light), &GLASS, Some(&user));
        assert_eq!(light.chrome.surface, LIGHT.background, "the dark section stays dark");
        assert_eq!(light.chrome.accent, 0xFF8800);

        let colors = Contrast { selection: 0xD6F550, selected_text: 0x201000, disabled: 0xBBBBBB };
        let contrast = Ink { contrast: Some(colors), surface: 0x0A1420, ..Ink::for_dark(true) };
        let system = System { contrast: Some(contrast), ..GLASS };
        let tokens = resolve(&classic, &system, Some(&user));
        assert_eq!(tokens.chrome, contrast);
        assert_eq!(tokens.terminal().background, 0x0A1420);
    }
}
