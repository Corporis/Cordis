//! What a terminal is drawn in and what the far side is told it is drawn
//! in — one choice (`Palette.chosen`), handed to every terminal view as its
//! style — and the window around it: light or dark, and Frosted Glass.

use cordis_core::terminal::Rgb;
use cordis_desktop_core::appearance::{self, Scheme};
use cordis_desktop_core::quick::TerminalAppearance;
use cordis_ui_gpui::Tokens;
use cordis_view::{Fonts, TerminalStyle};
use gpui::{App, WindowAppearance, WindowBackgroundAppearance};

use crate::platform;
use crate::workspace::Desktop;

/// How every terminal is drawn: the app's style ([`Tokens::terminal`] —
/// the theme's palette, `style.json` over it, a contrast theme over both —
/// and its selection), and Settings' size, padding and faces.
pub(crate) fn style(terminal: TerminalAppearance, tokens: &Tokens) -> TerminalStyle {
    style_in(terminal, tokens, super::fonts::chosen())
}

/// The same, in `fonts` rather than the faces Settings chose: the
/// snapshots draw in the renderer's own and read no settings.
pub(crate) fn style_in(
    terminal: TerminalAppearance,
    tokens: &Tokens,
    fonts: Fonts,
) -> TerminalStyle {
    TerminalStyle {
        colors: appearance::remote(&tokens.terminal()),
        accent: rgb(tokens.selection()),
        font_points: f32::from(terminal.font_points),
        fonts,
        padding: f32::from(terminal.padding),
        glass: tokens.glass,
    }
}

/// What is under the grid: the palette's background, and how opaque.
pub(crate) fn backdrop(tokens: &Tokens) -> (u32, f32) {
    (tokens.terminal().background, tokens.glass.unwrap_or(1.0))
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

#[cfg(windows)]
pub(crate) struct WindowScheme(Scheme);

#[cfg(windows)]
impl gpui::Global for WindowScheme {}

#[cfg(windows)]
pub(crate) fn track_native_frame<T: 'static>(window: &mut gpui::Window, cx: &mut gpui::Context<T>) {
    let apply = |window: &gpui::Window, cx: &App| {
        let dark = cx.try_global::<WindowScheme>().and_then(|scheme| scheme.0.forced());
        let contrast = cordis_ui_gpui::app_tokens(cx).map_or_else(
            || platform::contrast_ink().is_some(),
            |tokens| tokens.chrome.contrast.is_some(),
        );
        platform::set_frame_appearance(window, dark, contrast);
    };
    apply(window, cx);
    let update = move |_: &mut T, window: &mut gpui::Window, cx: &mut gpui::Context<T>| {
        apply(window, cx);
    };
    cx.observe_global_in::<WindowScheme>(window, update).detach();
    cx.observe_global_in::<cordis_ui_gpui::AppTokens>(window, update).detach();
    cx.observe_window_activation(window, update).detach();
}

pub(crate) fn system_window_appearance(fallback: WindowAppearance) -> WindowAppearance {
    #[cfg(windows)]
    if let Some(dark) = platform::system_dark() {
        return if dark { WindowAppearance::Dark } else { WindowAppearance::Light };
    }
    fallback
}

fn preferred_appearance(scheme: Scheme) -> Option<WindowAppearance> {
    scheme.forced().map(|dark| if dark { WindowAppearance::Dark } else { WindowAppearance::Light })
}

/// Settings ▸ Appearance on the app and the workspace window: light or dark
/// for every window (`preferredColorScheme`), and the workspace's glass.
pub(crate) fn apply_window_look(
    terminal: TerminalAppearance,
    previous: Option<TerminalAppearance>,
    cx: &mut App,
) {
    #[cfg(windows)]
    if previous.is_none_or(|old| old.scheme != terminal.scheme) {
        // GPUI's Windows backend reports the system scheme and has no override.
        cx.set_global(WindowScheme(terminal.scheme));
        platform::set_quick_look_scheme(terminal.scheme.forced());
    }
    #[cfg(not(windows))]
    cx.set_window_appearance(preferred_appearance(terminal.scheme));
    let background = window_background(terminal);
    // The canvas supplies the tint. A tint adjustment can keep the existing
    // native blur, avoiding a refresh of the backdrop on every step.
    if cfg!(windows) && previous.is_some_and(|old| window_background(old) == background) {
        return;
    }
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
    #[cfg(target_os = "macos")]
    platform::sync_fullscreen_glass();
}

#[cfg(test)]
mod tests {
    use cordis_desktop_core::appearance::{SOFT_DARK, SOFT_LIGHT, Theme, remote};
    use cordis_desktop_core::tokens::{self, System};

    use super::*;

    fn tokens(
        terminal: TerminalAppearance,
        dark: bool,
        contrast: Option<cordis_ui_gpui::Ink>,
    ) -> Tokens {
        tokens::resolve(&terminal, &System { dark, contrast, ..System::default() }, None)
    }

    #[test]
    fn a_terminal_is_drawn_in_the_colours_settings_chose_for_the_window() {
        let soft = TerminalAppearance { theme: Theme::Soft, ..Default::default() };
        let drawn =
            |terminal, dark| style_in(terminal, &tokens(terminal, dark, None), Fonts::default());
        assert_eq!(drawn(soft, true).colors, remote(&SOFT_DARK));
        assert_eq!(drawn(soft, false).colors, remote(&SOFT_LIGHT));
        // Settings' Light wins over a dark window.
        let light = TerminalAppearance { scheme: Scheme::Light, ..soft };
        assert_eq!(drawn(light, true).colors, remote(&SOFT_LIGHT));
        // The selection is the chrome's accent.
        let accent = tokens(soft, true, None).chrome.accent;
        assert_eq!(drawn(soft, true).accent, rgb(accent));
    }

    #[test]
    fn terminal_contrast_uses_system_defaults_and_keeps_ansi_colors() {
        let soft = TerminalAppearance { theme: Theme::Soft, ..Default::default() };
        let contrast = cordis_ui_gpui::Ink {
            surface: 0xFFF9E5,
            text: 0x231204,
            accent: 0x0000A0,
            // A contrast theme's ink names its selection pairs, as Windows' does.
            contrast: Some(cordis_ui::Contrast {
                selection: 0x006810,
                selected_text: 0xFFFFFF,
                disabled: 0x898989,
            }),
            ..cordis_ui_gpui::Ink::for_dark(false)
        };
        let colors = tokens(soft, true, Some(contrast)).terminal();
        assert_eq!(colors.background, contrast.surface);
        assert_eq!(colors.foreground, contrast.text);
        assert_eq!(colors.cursor, contrast.accent);
        assert_eq!(colors.ansi, SOFT_DARK.ansi);
    }
}
