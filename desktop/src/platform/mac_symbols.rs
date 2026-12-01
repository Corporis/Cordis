//! The chrome's marks as the Mac app draws them: SF Symbols at the
//! `UIStyle` sizes, rendered once per colour into a PNG GPUI can show.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gpui::{Image, ImageFormat};
use objc2::{AllocAnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSApplication, NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSCompositingOperation,
    NSDeviceRGBColorSpace, NSFontWeight, NSFontWeightMedium, NSFontWeightRegular,
    NSFontWeightSemibold, NSGraphicsContext, NSImage, NSImageSymbolConfiguration,
    NSImageSymbolScale, NSRectFillUsingOperation,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
use tether_desktop_core::sync::lock;
use tether_ui_gpui::{Drawn, Style, Symbols};

/// Pixels per point in the PNG. GPUI scales it down to the display.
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

fn weight(style: Style) -> NSFontWeight {
    // SAFETY: AppKit's font weight constants are immutable statics.
    unsafe {
        match style {
            Style::Bar => NSFontWeightRegular,
            Style::Symbol | Style::Badge | Style::Tile | Style::Key | Style::Row => {
                NSFontWeightMedium
            }
            Style::Accessory | Style::TabClose | Style::Caption => NSFontWeightSemibold,
        }
    }
}

fn render(name: &str, style: Style, rgb: u32, alpha: f32) -> Option<Drawn> {
    if name.is_empty() {
        return None;
    }
    let name = NSString::from_str(name);
    let base = NSImage::imageWithSystemSymbolName_accessibilityDescription(&name, None)?;
    let mut config = NSImageSymbolConfiguration::configurationWithPointSize_weight(
        f64::from(style.points()),
        weight(style),
    );
    if style == Style::Badge {
        let large = NSImageSymbolConfiguration::configurationWithScale(NSImageSymbolScale::Large);
        config = config.configurationByApplyingConfiguration(&large);
    }
    let image = base.imageWithSymbolConfiguration(&config)?;
    let size = image.size();
    let channel = |shift: u32| f64::from((rgb >> shift) & 0xFF) / 255.0;
    let color = NSColor::colorWithSRGBRed_green_blue_alpha(
        channel(16),
        channel(8),
        channel(0),
        f64::from(alpha),
    );
    let png = encode(&image, size, Some(&color))?;
    Some(Drawn {
        image: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
        width: size.width as f32,
        height: size.height as f32,
    })
}

/// `NSApp.applicationIconImage` at `points` square, as the Settings footer shows it.
pub fn app_icon(points: f64) -> Option<Arc<Image>> {
    let main = MainThreadMarker::new()?;
    let image = NSApplication::sharedApplication(main).applicationIconImage()?;
    let png = encode(&image, NSSize::new(points, points), None)?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)))
}

/// `image` drawn `size` points at [`SCALE`] into a PNG, in `color` when one is given.
fn encode(image: &NSImage, size: NSSize, color: Option<&NSColor>) -> Option<Vec<u8>> {
    let wide = (size.width * SCALE).ceil() as isize;
    let high = (size.height * SCALE).ceil() as isize;
    if wide <= 0 || high <= 0 {
        return None;
    }
    // SAFETY: a fresh bitmap of the given size, with AppKit allocating the planes.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            wide,
            high,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
    }?;
    rep.setSize(size);
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    let bounds = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(size.width, size.height));
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    image.drawInRect(bounds);
    if let Some(color) = color {
        color.set();
        // The symbol's own pixels take the colour; the rest stays clear.
        NSRectFillUsingOperation(bounds, NSCompositingOperation::SourceAtop);
    }
    NSGraphicsContext::restoreGraphicsState_class();
    // SAFETY: an empty property dictionary is a valid argument.
    let png = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(png.to_vec())
}
