//! The chrome's symbols.
//!
//! On a Mac they are SF Symbols, the same ones the Mac app draws, rendered
//! by the host through [`Symbols`] — this crate calls no platform API. A
//! host that renders none gets the bundled SVG stand-ins, drawn by GPUI in
//! the label's colour; it installs [`Assets`] with `Application::with_assets`.

use std::borrow::Cow;
use std::sync::Arc;

use gpui::{AnyElement, AssetSource, SharedString, img, prelude::*, px, svg};

pub use tether_ui::Icon;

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

/// The Mac app's symbol fonts (`UIStyle`, `Chrome.tabClose`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Style {
    /// `UIStyle.symbol`: 11pt, medium.
    Symbol,
    /// `UIStyle.symbol` in a sidebar badge, where a Mac list draws it at
    /// the large scale.
    Badge,
    /// `UIStyle.accessory`: 10pt, semibold.
    Accessory,
    /// `Chrome.tabClose`: 9pt, semibold.
    TabClose,
    /// `QuietMark`: `UIStyle.Mark.tileWidth`, medium.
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
    // SVG stand-ins are drawn a little larger than the point size, as a symbol's box is.
    let size = match style {
        Style::Badge => style.points() * LARGE + 2.0,
        _ => style.points() + 2.0,
    };
    svg()
        .path(icon.path())
        .flex_none()
        .size(px(size))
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
}
