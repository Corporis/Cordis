//! The chrome's symbols.
//!
//! On a Mac they are SF Symbols, rendered
//! by the host through [`Symbols`] — this crate calls no platform API. A
//! host that renders none gets the bundled SVG stand-ins, drawn by GPUI in
//! the label's colour; it installs [`Assets`] with `Application::with_assets`.

use std::borrow::Cow;
use std::sync::Arc;

use gpui::{AnyElement, AssetSource, SharedString, img, prelude::*, px, svg};

pub use cordis_ui::Icon;

/// The chrome's icons, by the paths [`Icon::path`] names. A path this crate
/// does not own is absent, not an error.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(Icon::ALL
            .iter()
            .find(|icon| icon.path() == path)
            .map(|icon| Cow::Borrowed(icon.bytes())))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Icon::ALL
            .iter()
            .map(|icon| icon.path())
            .filter(|known| known.starts_with(path))
            .map(SharedString::from)
            .collect())
    }
}

/// The symbols' fonts, by where they stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Style {
    /// A control's symbol: 11pt, medium.
    Symbol,
    /// A control's symbol in a sidebar badge, where a Mac list draws it at
    /// the large scale.
    Badge,
    /// An accessory's: 10pt, semibold.
    Accessory,
    /// A tab's close button: 9pt, semibold.
    TabClose,
    /// A quiet mark, a tile's width: medium.
    Tile,
    /// A phone's bar button: UIKit's 17pt, regular.
    Bar,
    /// A key on a phone's key bar, at the footnote size it labels keys
    /// with: 13pt, medium.
    Key,
    /// A disclosure chevron or a menu's mark: 13pt, semibold.
    Caption,
    /// The symbol in a phone list row's tile: 15pt, medium.
    Row,
}

impl Style {
    pub fn points(self) -> f32 {
        match self {
            Self::Symbol | Self::Badge => 11.0,
            Self::Accessory => 10.0,
            Self::TabClose => 9.0,
            Self::Tile => 30.0,
            Self::Bar => 17.0,
            Self::Row => 15.0,
            Self::Key | Self::Caption => 13.0,
        }
    }

    /// The bundled SVG's full layout box, including its breathing room.
    pub(crate) fn svg_points(self) -> f32 {
        let points = self.points();
        if self == Self::Badge { points * LARGE + 2.0 } else { points + 2.0 }
    }
}

/// How much larger a symbol's large scale draws than its point size.
const LARGE: f32 = 1.3;

/// A symbol the host rendered, with its size in points.
#[derive(Clone, Debug)]
pub struct Drawn {
    pub image: Arc<gpui::Image>,
    pub width: f32,
    pub height: f32,
}

/// The platform's symbols, by SF Symbol name. `rgb` and `alpha` are the
/// colour to draw in. `None` falls back to the bundled SVG.
pub trait Symbols: Send + Sync + 'static {
    fn draw(&self, name: &str, style: Style, rgb: u32, alpha: f32) -> Option<Drawn>;
}

/// The connecting mark (`ProgressView`, mini): an arc that turns.
pub(crate) fn spinner(rgb: u32, alpha: f32) -> AnyElement {
    use gpui::{Animation, AnimationExt, Transformation, percentage};
    svg()
        .path(Icon::Spinner.path())
        .flex_none()
        .size(px(Style::Symbol.points()))
        .text_color(gpui::rgb(rgb).opacity(alpha))
        .with_animation(
            "connecting",
            Animation::new(std::time::Duration::from_secs(1)).repeat(),
            |svg, turned| svg.with_transformation(Transformation::rotate(percentage(turned))),
        )
        .into_any_element()
}

pub(crate) fn icon(
    symbols: Option<&dyn Symbols>,
    icon: Icon,
    style: Style,
    rgb: u32,
    alpha: f32,
) -> AnyElement {
    let system = !icon.system_name().is_empty();
    if let Some(drawn) = symbols
        .filter(|_| system)
        .and_then(|symbols| symbols.draw(icon.system_name(), style, rgb, alpha))
    {
        return img(drawn.image)
            .flex_none()
            .w(px(drawn.width))
            .h(px(drawn.height))
            .into_any_element();
    }
    svg()
        .path(icon.path())
        .flex_none()
        .size(px(style.svg_points()))
        .text_color(gpui::rgb(rgb).opacity(alpha))
        .into_any_element()
}

/// A symbol a plugin named: the platform's, else the bundled mark of
/// that name, else nothing in a box of the same size.
pub(crate) fn named_symbol(
    symbols: Option<&dyn Symbols>,
    name: &str,
    style: Style,
    rgb: u32,
    alpha: f32,
) -> AnyElement {
    symbol_or(symbols, name, Icon::named(name), style, rgb, alpha)
}

/// The platform's symbol `name`, else the bundled `fallback`, else nothing
/// in a box of the same size.
pub(crate) fn symbol_or(
    symbols: Option<&dyn Symbols>,
    name: &str,
    fallback: Option<Icon>,
    style: Style,
    rgb: u32,
    alpha: f32,
) -> AnyElement {
    if let Some(drawn) = symbols.and_then(|symbols| symbols.draw(name, style, rgb, alpha)) {
        return img(drawn.image)
            .flex_none()
            .w(px(drawn.width))
            .h(px(drawn.height))
            .into_any_element();
    }
    match fallback {
        Some(which) => icon(None, which, style, rgb, alpha),
        None => gpui::div().flex_none().size(px(style.points() + 2.0)).into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_loads_as_svg() {
        for icon in Icon::ALL {
            let bytes = Assets.load(icon.path()).unwrap().unwrap_or_else(|| panic!("{icon:?}"));
            let text = std::str::from_utf8(&bytes).unwrap();
            assert!(text.starts_with("<svg") && text.trim_end().ends_with("</svg>"), "{icon:?}");
        }
        assert!(Assets.load("icons/missing.svg").unwrap().is_none());
        assert_eq!(Assets.list("icons/").unwrap().len(), Icon::ALL.len());
    }

    #[test]
    fn built_in_status_buttons_have_icons_without_system_symbols() {
        assert_eq!(Icon::named("folder"), Some(Icon::Files));
        assert_eq!(Icon::named("rectangle.3.offgrid"), Some(Icon::SplitPanes));
        assert_eq!(Icon::named("network"), Some(Icon::Network));
    }
}
