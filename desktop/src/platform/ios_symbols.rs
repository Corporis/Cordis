//! The chrome's marks on a phone: SF Symbols, as UIKit draws them, rendered
//! once per colour into a PNG GPUI can show (`mac_symbols` on a Mac).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gpui::{Image, ImageFormat};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::NSString;
use std::ptr::NonNull;

use block2::RcBlock;
use cordis_desktop_core::sync::lock;
use cordis_ui_gpui::{Drawn, Style, Symbols};
use objc2::{AllocAnyThread, Message};
use objc2_ui_kit::{
    UIColor, UIGraphicsImageRenderer, UIGraphicsImageRendererContext,
    UIGraphicsImageRendererFormat, UIImage, UIImageRenderingMode, UIImageSymbolConfiguration,
    UIImageSymbolScale, UIImageSymbolWeight,
};

/// Pixels per point in the PNG: a phone's screen.
const SCALE: f64 = 3.0;

type Key = (String, Style, u32, u32);

#[derive(Default)]
pub struct SfSymbols {
    drawn: Mutex<HashMap<Key, Option<Drawn>>>,
}

impl Symbols for SfSymbols {
    fn draw(&self, name: &str, style: Style, rgb: u32, alpha: f32) -> Option<Drawn> {
        let key = (name.to_owned(), style, rgb, alpha.to_bits());
        let mut drawn = lock(&self.drawn);
        drawn.entry(key).or_insert_with(|| render(name, style, rgb, alpha)).clone()
    }
}

fn weight(style: Style) -> UIImageSymbolWeight {
    match style {
        Style::Bar => UIImageSymbolWeight::Regular,
        Style::Symbol | Style::Badge | Style::Tile | Style::Key | Style::Row => {
            UIImageSymbolWeight::Medium
        }
        Style::Accessory | Style::TabClose | Style::Caption => UIImageSymbolWeight::Semibold,
    }
}

fn render(name: &str, style: Style, rgb: u32, alpha: f32) -> Option<Drawn> {
    if name.is_empty() {
        return None;
    }
    let scale =
        if style == Style::Badge { UIImageSymbolScale::Large } else { UIImageSymbolScale::Medium };
    let config = UIImageSymbolConfiguration::configurationWithPointSize_weight_scale(
        f64::from(style.points()),
        weight(style),
        scale,
    );
    let image =
        UIImage::systemImageNamed_withConfiguration(&NSString::from_str(name), Some(&config))?;
    let channel = |shift: u32| f64::from((rgb >> shift) & 0xFF) / 255.0;
    let color = UIColor::colorWithRed_green_blue_alpha(
        channel(16),
        channel(8),
        channel(0),
        f64::from(alpha),
    );
    let tinted =
        image.imageWithTintColor_renderingMode(&color, UIImageRenderingMode::AlwaysOriginal);
    // SAFETY: reading a UIImage's size has no preconditions.
    let size = unsafe { tinted.size() };
    let png = encode(&tinted, size)?;
    Some(Drawn {
        image: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
        width: size.width as f32,
        height: size.height as f32,
    })
}

/// `image` drawn `size` points at [`SCALE`] into a PNG.
fn encode(image: &UIImage, size: CGSize) -> Option<Vec<u8>> {
    if size.width <= 0.0 || size.height <= 0.0 {
        return None;
    }
    let format = UIGraphicsImageRendererFormat::preferredFormat();
    format.setScale(SCALE);
    format.setOpaque(false);
    let renderer = UIGraphicsImageRenderer::initWithSize_format(
        UIGraphicsImageRenderer::alloc(),
        size,
        &format,
    );
    let image = image.retain();
    let draw = RcBlock::new(move |_: NonNull<UIGraphicsImageRendererContext>| {
        image.drawInRect(CGRect::new(CGPoint::new(0.0, 0.0), size));
    });
    // SAFETY: the block draws only into the context the renderer made for it.
    let png = unsafe { renderer.PNGDataWithActions(RcBlock::as_ptr(&draw)) };
    Some(png.to_vec())
}
