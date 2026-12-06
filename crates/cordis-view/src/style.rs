//! How a terminal view draws, as plain data a host hands down.
//!
//! The colours are one choice (`Palette.chosen`): what the grid is drawn
//! with is what the far side is told it is drawn with, so a program that
//! asks "what is your background?" paints itself for the window it is in.
// What turns a style into a drawing is the view's.

use cordis_core::terminal::{Palette, Rgb};
use cordis_render::Rgba;

/// A selection over glyphs: still readable.
const TEXT_SELECTION_OPACITY: f32 = 0.40;

/// The faces a terminal is drawn in, by family name. Empty is the
/// renderer's own monospace, and its own fallback for wide characters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fonts {
    pub primary: String,
    pub wide: String,
}

/// What a terminal view draws with.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalStyle {
    /// The sixteen ANSI colours, the background, the foreground and the
    /// cursor: drawn, and answered when the far side asks.
    pub colors: Palette,
    /// The selection's tint and a hovered link's underline.
    pub accent: Rgb,
    pub font_points: f32,
    pub fonts: Fonts,
    /// The least margin at the sides of the grid, in points.
    pub padding: f32,
    /// See-through, at this opacity: the grid's background is clear, so
    /// whatever the host draws behind the view shows, and a program's own
    /// backgrounds are drawn at this opacity. `None` is opaque.
    pub glass: Option<f32>,
}

impl Default for TerminalStyle {
    /// The renderer's dark palette, at 13 points, opaque.
    fn default() -> Self {
        let dark = cordis_render::Palette::dark();
        let colors = Palette {
            foreground: rgb(dark.foreground),
            background: rgb(dark.background),
            cursor: rgb(dark.cursor),
            ansi: std::array::from_fn(|index| {
                rgb(if index < 8 { dark.normal[index] } else { dark.bright[index - 8] })
            }),
        };
        Self {
            colors,
            accent: Rgb::new(0x0A, 0x84, 0xFF),
            font_points: 13.0,
            fonts: Fonts::default(),
            padding: 12.0,
            glass: None,
        }
    }
}

impl TerminalStyle {
    /// Whether the grid has to be measured and fitted again for `next`.
    pub(crate) fn remeasures(&self, next: &Self) -> bool {
        self.font_points != next.font_points
            || self.padding != next.padding
            || self.fonts != next.fonts
    }

    /// The palette the renderer draws with. Over glass the host's backdrop
    /// is the background, so the grid's own is clear
    /// (`renderPalette(backgroundOpacity: 0)`). Public for a consumer that
    /// draws a frame itself, off screen, with what the view would.
    pub fn render_palette(&self) -> cordis_render::Palette {
        let colors = &self.colors;
        let alpha = if self.glass.is_some() { 0.0 } else { 1.0 };
        let ansi = colors.ansi.map(rgba);
        cordis_render::Palette {
            background: Rgba { alpha, ..rgba(colors.background) },
            foreground: rgba(colors.foreground),
            cursor: rgba(colors.cursor),
            normal: std::array::from_fn(|index| ansi[index]),
            bright: std::array::from_fn(|index| ansi[index + 8]),
            // The surface draws a program's own backgrounds at its own
            // opacity (`set_cell_background_opacity`), whatever is given here.
            cell_background_opacity: 1.0,
        }
    }

    /// The selection's tint and the link underline's colour.
    pub fn overlay_colors(&self) -> (Rgba, Rgba) {
        let accent = rgba(self.accent);
        (Rgba { alpha: TEXT_SELECTION_OPACITY, ..accent }, accent)
    }

    /// A search's matches, and the one a person is on: the find yellow a
    /// Mac marks found text with, apart from the selection's accent.
    pub(crate) fn found_colors(&self) -> (Rgba, Rgba) {
        (Rgba::new(1.0, 0.84, 0.04, 0.32), Rgba::new(1.0, 0.62, 0.04, 0.72))
    }
}

fn rgba(color: Rgb) -> Rgba {
    let channel = |value: u8| f32::from(value) / 255.0;
    Rgba::new(channel(color.red), channel(color.green), channel(color.blue), 1.0)
}

fn rgb(color: Rgba) -> Rgb {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgb::new(channel(color.red), channel(color.green), channel(color.blue))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_clears_the_grid_background_and_keeps_the_rest() {
        let opaque = TerminalStyle {
            colors: Palette {
                background: Rgb::new(0x12, 0x14, 0x1A),
                ..TerminalStyle::default().colors
            },
            ..TerminalStyle::default()
        };
        let drawn = opaque.render_palette();
        assert_eq!(
            drawn.background,
            Rgba::new(0x12 as f32 / 255.0, 0x14 as f32 / 255.0, 0x1A as f32 / 255.0, 1.0)
        );
        let glass = TerminalStyle { glass: Some(0.6), ..opaque.clone() };
        assert_eq!(glass.render_palette().background.alpha, 0.0);
        assert_eq!(glass.render_palette().foreground, drawn.foreground);
        assert_eq!(drawn.normal[1], rgba(opaque.colors.ansi[1]));
        assert_eq!(drawn.bright[1], rgba(opaque.colors.ansi[9]));
    }

    #[test]
    fn only_the_face_its_size_and_the_margin_remeasure() {
        let style = TerminalStyle::default();
        assert!(!style.remeasures(&TerminalStyle { glass: Some(0.5), ..style.clone() }));
        assert!(style.remeasures(&TerminalStyle { font_points: 14.0, ..style.clone() }));
        assert!(style.remeasures(&TerminalStyle { padding: 0.0, ..style.clone() }));
        let fonts = Fonts { primary: "Menlo".into(), wide: String::new() };
        assert!(style.remeasures(&TerminalStyle { fonts, ..style.clone() }));
    }

    #[test]
    fn the_default_is_the_renderers_dark_palette() {
        let dark = cordis_render::Palette::dark();
        let colors = TerminalStyle::default().colors;
        assert_eq!(colors.background, rgb(dark.background));
        assert_eq!(colors.ansi[1], rgb(dark.normal[1]));
        assert_eq!(colors.ansi[9], rgb(dark.bright[1]));
    }
}
