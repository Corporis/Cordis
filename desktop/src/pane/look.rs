//! What a terminal is drawn in and what the far side is told it is drawn
//! in — one choice (`Palette.chosen`), handed to every terminal view as its
//! style — and the window around it: light or dark, and Frosted Glass.

use cordis_core::terminal::Rgb;
use cordis_desktop_core::appearance::{self, Colors, Scheme};
use cordis_desktop_core::quick::TerminalAppearance;
use cordis_view::{Fonts, TerminalStyle};
use gpui::{App, WindowAppearance, WindowBackgroundAppearance};

use crate::platform;
use crate::workspace::Desktop;

/// The colours Settings chose, for a window that is dark or not. Settings'
/// light or dark wins over the window's.
fn colors(terminal: TerminalAppearance, window_dark: bool) -> &'static Colors {
    appearance::colors(terminal.theme, terminal.scheme.is_dark(window_dark))
}

/// How every terminal is drawn: Settings ▸ Appearance, the faces Settings
/// chose, and the chrome's accent for the selection and a hovered link.
pub(crate) fn style(terminal: TerminalAppearance, window_dark: bool, accent: u32) -> TerminalStyle {
    style_in(terminal, window_dark, accent, super::fonts::chosen())
}

/// The same, in `fonts` rather than the faces Settings chose: the
/// snapshots draw in the renderer's own and read no settings.
pub(crate) fn style_in(
    terminal: TerminalAppearance,
    window_dark: bool,
    accent: u32,
    fonts: Fonts,
) -> TerminalStyle {
    TerminalStyle {
        colors: colors(terminal, window_dark).remote(),
        accent: rgb(accent),
        font_points: f32::from(terminal.font_points),
        fonts,
        padding: f32::from(terminal.padding),
        glass: glass(terminal),
    }
}

/// What is under the grid: the palette's background, and how opaque.
pub(crate) fn backdrop(terminal: TerminalAppearance, window_dark: bool) -> (u32, f32) {
    (colors(terminal, window_dark).background, glass(terminal).unwrap_or(1.0))
}

/// Frosted Glass's opacity, unless the system asks for an opaque window.
pub(crate) fn glass(terminal: TerminalAppearance) -> Option<f32> {
    appearance::glass(
        terminal.theme,
        terminal.opacity,
        platform::opaque_required() || !platform::GLASS,
    )
}

fn rgb(hex: u32) -> Rgb {
    Rgb::new((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// The workspace window's background: blurred under glass, else opaque.
pub(crate) fn window_background(terminal: TerminalAppearance) -> WindowBackgroundAppearance {
    if glass(terminal).is_some() {
        WindowBackgroundAppearance::Blurred
    } else {
        WindowBackgroundAppearance::Opaque
    }
}

/// Settings ▸ Appearance on the app and the workspace window: light or dark
/// for every window (`preferredColorScheme`), and the workspace's glass.
pub(crate) fn apply_window_look(terminal: TerminalAppearance, cx: &mut App) {
    cx.set_window_appearance(match terminal.scheme {
        Scheme::System => None,
        Scheme::Light => Some(WindowAppearance::Light),
        Scheme::Dark => Some(WindowAppearance::Dark),
    });
    let background = window_background(terminal);
    for window in cx.windows() {
        if window.downcast::<Desktop>().is_none() {
            continue;
        }
        let applied =
            window.update(cx, |_, window, _| window.set_background_appearance(background));
        if let Err(error) = applied {
            eprintln!("cordis-desktop: window background: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use cordis_desktop_core::appearance::{SOFT_DARK, SOFT_LIGHT, Theme};

    use super::*;

    #[test]
    fn a_terminal_is_drawn_in_the_colours_settings_chose_for_the_window() {
        let soft = TerminalAppearance { theme: Theme::Soft, ..Default::default() };
        assert_eq!(style(soft, true, 0x0A84FF).colors, SOFT_DARK.remote());
        assert_eq!(style(soft, false, 0x0A84FF).colors, SOFT_LIGHT.remote());
        // Settings' Light wins over a dark window.
        let light = TerminalAppearance { scheme: Scheme::Light, ..soft };
        assert_eq!(style(light, true, 0x0A84FF).colors, SOFT_LIGHT.remote());
        assert_eq!(style(soft, true, 0x0A84FF).accent, Rgb::new(0x0A, 0x84, 0xFF));
        assert_eq!(backdrop(soft, true).0, SOFT_DARK.background);
    }
}
