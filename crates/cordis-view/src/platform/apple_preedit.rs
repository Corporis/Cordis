//! The input method's composing text, drawn over the terminal as the Mac
//! `KeyCaptureView.draw` did, and the phone's key capture too: the label
//! colour, underlined, in the monospaced system font at 0.8 of a row, on the
//! text background with a 2pt radius and 3pt sides, kept inside the right
//! edge. Core Animation draws it on both; only the font, the colours and the
//! measuring are AppKit's on a Mac and UIKit's on an iPhone.
//!
//! It is a layer above the terminal's own: the surface covers whatever GPUI
//! draws, so nothing under it can show the text. Not on the wire yet — a
//! candidate has not been chosen — so the grid has nothing to draw.

use crate::model::grid::Area;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
#[cfg(target_os = "macos")]
use objc2_app_kit::{
    NSAttributedStringNSStringDrawing, NSColor as Color, NSFont as Font, NSFontAttributeName,
    NSFontWeightRegular as REGULAR, NSForegroundColorAttributeName, NSUnderlineStyleAttributeName,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGColor;
use objc2_foundation::{NSAttributedString, NSDictionary, NSNull, NSNumber, NSString};
use objc2_quartz_core::{CAAction, CALayer, CATextLayer, CATransaction};
#[cfg(target_os = "ios")]
use objc2_ui_kit::{
    NSAttributedStringNSStringDrawing, NSFontAttributeName, NSForegroundColorAttributeName,
    NSUnderlineStyleAttributeName, UIColor as Color, UIFont as Font,
    UIFontWeightRegular as REGULAR,
};

/// `NSUnderlineStyle.single`.
const UNDERLINE_SINGLE: isize = 1;
const SIDE: f64 = 3.0;

pub(super) struct Preedit {
    chip: Retained<CALayer>,
    text: Retained<CATextLayer>,
}

impl Preedit {
    pub(super) fn new(parent: &CALayer) -> Self {
        let chip = CALayer::new();
        still(&chip);
        chip.setHidden(true);
        chip.setCornerRadius(2.0);
        let text = CATextLayer::new();
        still(&text);
        chip.addSublayer(&text);
        parent.addSublayer(&chip);
        Self { chip, text }
    }

    /// `caret` is the cursor's cell in the parent's points, from its top left.
    /// An empty `marked` hides the chip.
    pub(super) fn show(&self, parent: &CALayer, marked: &str, caret: Area, row: f32, scale: f32) {
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.place(parent, marked, caret, row, scale);
        CATransaction::commit();
    }

    fn place(&self, parent: &CALayer, marked: &str, caret: Area, row: f32, scale: f32) {
        if marked.is_empty() {
            self.chip.setHidden(true);
            return;
        }
        let size = f64::from((row * 0.8).max(8.0));
        // SAFETY: the attribute keys and weights are immutable statics.
        let (font_key, color_key, underline_key, regular) = unsafe {
            (
                NSFontAttributeName,
                NSForegroundColorAttributeName,
                NSUnderlineStyleAttributeName,
                REGULAR,
            )
        };
        let font = Font::monospacedSystemFontOfSize_weight(size, regular);
        let color = Color::labelColor();
        let underline = NSNumber::new_isize(UNDERLINE_SINGLE);
        let values: [&AnyObject; 3] = [&font, &color, &underline];
        let attributes = NSDictionary::from_slices(&[font_key, color_key, underline_key], &values);
        // SAFETY: the attributes are a font, a colour and an underline style.
        let string = unsafe {
            NSAttributedString::new_with_attributes(&NSString::from_str(marked), &attributes)
        };
        let scale = f64::from(scale);
        // Whole device pixels, or Core Animation resamples the text's
        // bitmap onto the screen's and it comes out soft.
        let measured = string.size();
        let text = CGSize::new(pixels_up(measured.width, scale), pixels_up(measured.height, scale));
        let bounds = parent.bounds();
        let height = if caret.height > 0.0 { f64::from(caret.height) } else { f64::from(row) };
        let height = pixels_up(height, scale);
        let width = text.width + SIDE * 2.0;
        let mut x = f64::from(caret.x);
        if x + width > bounds.size.width {
            x = (bounds.size.width - width).max(0.0);
        }
        let top = f64::from(caret.y);
        let y =
            if super::apple::top_down(parent) { top } else { bounds.size.height - top - height };
        // The terminal's own layer can sit between pixels: snap where the
        // chip lands on the screen, not only where it is in that layer.
        let origin = parent.frame().origin;
        let x = pixels(origin.x + x, scale) - origin.x;
        let y = pixels(origin.y + y, scale) - origin.y;
        self.chip.setFrame(CGRect::new(CGPoint::new(x, y), CGSize::new(width, height)));
        self.chip.setBackgroundColor(Some(&text_background()));
        self.chip.setContentsScale(scale);
        let inset = pixels(((height - text.height) / 2.0).max(0.0), scale);
        self.text.setFrame(CGRect::new(CGPoint::new(SIDE, inset), text));
        self.text.setContentsScale(scale);
        // SAFETY: a CATextLayer takes an attributed string as its string.
        unsafe { self.text.setString(Some(&string)) };
        self.chip.setHidden(false);
    }
}

/// `points` on the nearest device pixel.
fn pixels(points: f64, scale: f64) -> f64 {
    if scale > 0.0 { (points * scale).round() / scale } else { points }
}

/// `points` grown to a whole number of device pixels.
fn pixels_up(points: f64, scale: f64) -> f64 {
    if scale > 0.0 { (points * scale).ceil() / scale } else { points }
}

/// What text is typed on: the text background on a Mac, the system
/// background on an iPhone, which has no other.
#[cfg(target_os = "macos")]
fn text_background() -> Retained<CGColor> {
    Color::textBackgroundColor().CGColor()
}

#[cfg(target_os = "ios")]
fn text_background() -> Retained<CGColor> {
    // SAFETY: a system colour's CGColor, resolved for the current traits.
    unsafe { Color::systemBackgroundColor().CGColor() }
}

/// No implicit animation, whatever transaction a change lands in: a layer
/// of our own fades and slides each change over a quarter second, and the
/// composing text trails behind what was typed. The Mac view drew it at once.
fn still(layer: &CALayer) {
    let keys = [
        "bounds",
        "position",
        "frame",
        "hidden",
        "contents",
        "string",
        "backgroundColor",
        "onOrderIn",
        "onOrderOut",
        "sublayers",
    ]
    .map(NSString::from_str);
    let keys: Vec<&NSString> = keys.iter().map(|key| &**key).collect();
    let none = NSNull::null();
    let none: &ProtocolObject<dyn CAAction> = ProtocolObject::from_ref(&*none);
    let values: Vec<&ProtocolObject<dyn CAAction>> = keys.iter().map(|_| none).collect();
    let actions = NSDictionary::from_slices(&keys, &values);
    layer.setActions(Some(&actions));
}

impl Drop for Preedit {
    fn drop(&mut self) {
        self.chip.removeFromSuperlayer();
    }
}

#[cfg(test)]
mod tests {
    use super::{pixels, pixels_up};

    /// A chip between pixels is resampled onto the screen and blurs.
    #[test]
    fn the_composing_text_lands_on_whole_device_pixels() {
        assert_eq!(pixels(10.3, 2.0), 10.5);
        assert_eq!(pixels(10.2, 2.0), 10.0);
        assert_eq!(pixels_up(75.26, 2.0), 75.5);
        assert_eq!(pixels_up(16.0, 2.0), 16.0);
        assert_eq!(pixels(7.4, 1.0), 7.0);
        assert_eq!(pixels(7.4, 0.0), 7.4);
    }
}
