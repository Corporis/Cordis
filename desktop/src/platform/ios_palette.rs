//! A phone's chrome in the system's own colours: UIKit's semantic colours,
//! resolved for light or dark, so the bars, lists, menus and keys are the
//! ones every iPhone app draws — Increase Contrast included, since UIKit
//! resolves that too.

use std::ptr::NonNull;

use cordis_ui_gpui::{Ink, PhoneColors};
use objc2::runtime::ProtocolObject;
use objc2_ui_kit::{
    UIColor, UIMutableTraits, UITraitCollection, UIUserInterfaceLevel, UIUserInterfaceStyle,
};

/// The chrome's ink and a phone's surfaces, light or dark. `elevated` is a
/// presented sheet's: dark, its backgrounds are the lighter ones UIKit
/// draws a sheet in, so it stands off what it covers.
pub fn phone_ink(dark: bool, elevated: bool) -> (Ink, PhoneColors) {
    let style = if dark { UIUserInterfaceStyle::Dark } else { UIUserInterfaceStyle::Light };
    let level = if elevated { UIUserInterfaceLevel::Elevated } else { UIUserInterfaceLevel::Base };
    let traits = {
        let set =
            block2::RcBlock::new(move |traits: NonNull<ProtocolObject<dyn UIMutableTraits>>| {
                // SAFETY: the mutable traits UIKit hands the block, alive for its call.
                let traits = unsafe { traits.as_ref() };
                traits.setUserInterfaceStyle(style);
                traits.setUserInterfaceLevel(level);
            });
        // SAFETY: a block of the declared signature, alive for the call.
        unsafe { UITraitCollection::traitCollectionWithTraits(block2::RcBlock::as_ptr(&set)) }
    };
    let resolve = |color: objc2::rc::Retained<UIColor>| rgba(&color, &traits);
    let (text, text_alpha) = resolve(UIColor::labelColor());
    let (subtle, subtle_alpha) = resolve(UIColor::secondaryLabelColor());
    let (separator, separator_alpha) = resolve(UIColor::separatorColor());
    let ink = Ink {
        text,
        subtle,
        separator,
        accent: resolve(UIColor::systemBlueColor()).0,
        surface: resolve(UIColor::systemGroupedBackgroundColor()).0,
        presence: resolve(UIColor::systemGreenColor()).0,
        warning: resolve(UIColor::systemOrangeColor()).0,
        danger: resolve(UIColor::systemRedColor()).0,
        text_alpha,
        subtle_alpha,
        separator_alpha,
        radius: cordis_ui::Radii::DEFAULT,
        contrast: None,
    };
    let colors = PhoneColors {
        cell: resolve(UIColor::secondarySystemGroupedBackgroundColor()).0,
        // A bar over content, as its default appearance is drawn opaque.
        bar: resolve(UIColor::secondarySystemBackgroundColor()).0,
        menu: resolve(UIColor::tertiarySystemBackgroundColor()).0,
        keys: resolve(UIColor::systemGray5Color()).0,
        key: if dark {
            resolve(UIColor::systemGray3Color()).0
        } else {
            resolve(UIColor::systemBackgroundColor()).0
        },
        pressed: resolve(UIColor::systemGray4Color()).0,
        tertiary: resolve(UIColor::tertiaryLabelColor()),
        fill: resolve(UIColor::tertiarySystemFillColor()),
    };
    (ink, colors)
}

/// `color` resolved for `traits`, as `0xRRGGBB` and its opacity.
fn rgba(color: &UIColor, traits: &UITraitCollection) -> (u32, f32) {
    let resolved = color.resolvedColorWithTraitCollection(traits);
    let (mut red, mut green, mut blue, mut alpha) = (0.0, 0.0, 0.0, 0.0);
    // SAFETY: four valid out-pointers; UIKit writes the sRGB components.
    unsafe {
        resolved.getRed_green_blue_alpha(&mut red, &mut green, &mut blue, &mut alpha);
    }
    let channel = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    ((channel(red) << 16) | (channel(green) << 8) | channel(blue), alpha as f32)
}
