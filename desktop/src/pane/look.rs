//! What a terminal is drawn in and what the far side is told it is drawn
//! in — one choice (`Palette.chosen`) — and the window around it: light or
//! dark, and Frosted Glass.

use gpui::{App, WindowAppearance, WindowBackgroundAppearance};
use tether_desktop::appearance::{self, Colors, Scheme};
use tether_desktop::quick::TerminalAppearance;
use tether_ffi::{PaletteDto, RgbaDto};

use super::Pane;
use crate::platform;
use crate::workspace::Desktop;

impl Pane {
    /// Whether the window is dark, as GPUI last drew it. A change is told
    /// to the far side and drawn.
    pub fn set_window_dark(&mut self, dark: bool) {
        if self.window_dark == Some(dark) {
            return;
        }
        self.window_dark = Some(dark);
        if self.tell_palette() {
            self.full_redraw = true;
            self.draw();
        }
    }

    /// Settings' light or dark, or the window's. `None` until it is known.
    fn dark(&self) -> Option<bool> {
        self.appearance.scheme.forced().or(self.window_dark)
    }

    fn colors(&self) -> &'static Colors {
        appearance::colors(self.appearance.theme, self.dark().unwrap_or(true))
    }

    /// Tells the far side what this terminal draws with, when that changed.
    /// Nothing before light or dark is known: a program paints itself once,
    /// for the answer it got. `true` when the colours changed.
    pub(super) fn tell_palette(&mut self) -> bool {
        if self.dark().is_none() {
            return false;
        }
        let colors = *self.colors();
        if self.told == Some(colors) {
            return false;
        }
        self.told = Some(colors);
        if let Err(error) = self.session.set_palette(Some(colors.remote())) {
            eprintln!("tether-desktop: palette: {error}");
        }
        true
    }

    /// Over glass the window's tint is the background, so the grid's own is
    /// clear (`renderPalette(backgroundOpacity: 0)`).
    pub(super) fn render_palette(&self) -> PaletteDto {
        let colors = self.colors();
        let alpha = if self.glass.is_some() { 0.0 } else { 1.0 };
        PaletteDto {
            background: RgbaDto { alpha, ..srgb(colors.background) },
            foreground: srgb(colors.foreground),
            cursor: srgb(colors.cursor),
            ansi: colors.ansi.iter().map(|&hex| srgb(hex)).collect(),
        }
    }

    /// See-through over glass, with a program's own backgrounds drawn at
    /// the window's opacity; opaque otherwise.
    pub(super) fn apply_glass(&self) {
        self.layer.set_translucent(self.glass.is_some());
        if let Some(surface) = &self.surface {
            surface.set_cell_background_opacity(self.glass.unwrap_or(1.0));
        }
    }

    /// What is under the grid: the palette's background, and how opaque.
    pub(crate) fn backdrop(&self) -> (u32, f32) {
        (self.colors().background, self.glass.unwrap_or(1.0))
    }
}

/// Frosted Glass's opacity, unless the system asks for an opaque window.
pub(crate) fn glass(terminal: TerminalAppearance) -> Option<f32> {
    appearance::glass(terminal.theme, terminal.opacity, platform::opaque_required())
}

pub(super) fn srgb(hex: u32) -> RgbaDto {
    let channel = |shift: u32| ((hex >> shift) & 0xFF) as f32 / 255.0;
    RgbaDto { red: channel(16), green: channel(8), blue: channel(0), alpha: 1.0 }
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
            eprintln!("tether-desktop: window background: {error}");
        }
    }
}
