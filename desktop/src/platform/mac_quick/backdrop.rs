//! A native fullscreen Space can leave GPUI's behind-window blur looking at
//! a solid colour. Give the same effect view something to sample in-window.

use objc2::{AnyThread, MainThreadOnly, rc::Retained, runtime::Bool};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSColor, NSGradient, NSImage, NSImageScaling, NSImageView,
    NSVisualEffectBlendingMode, NSVisualEffectView, NSWindow, NSWindowOrderingMode, NSWorkspace,
};
use objc2_foundation::{NSRect, NSSize};

pub(super) fn sync(
    window: &NSWindow,
    fullscreen: bool,
    backdrop: &mut Option<Retained<NSImageView>>,
) {
    let Some(content) = window.contentView() else { return };
    let views = content.subviews();
    let effect = (0..views.count())
        .find_map(|index| views.objectAtIndex(index).downcast::<NSVisualEffectView>().ok());
    if !fullscreen || effect.is_none() {
        if let Some(old) = backdrop.take() {
            if let Some(effect) = effect {
                effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            }
            old.removeFromSuperview();
        }
        return;
    }
    let Some(effect) = effect else { return };
    if backdrop.is_none() {
        let image = window
            .screen()
            .and_then(|screen| NSWorkspace::sharedWorkspace().desktopImageURLForScreen(&screen))
            .and_then(|url| NSImage::initWithContentsOfURL(NSImage::alloc(), &url))
            .unwrap_or_else(fallback);
        let view = NSImageView::imageViewWithImage(&image, window.mtm());
        view.setImageScaling(NSImageScaling::ScaleAxesIndependently);
        view.setFrame(content.bounds());
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        content.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Below, Some(&effect));
        *backdrop = Some(view);
    }
    effect.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
}

// Dynamic wallpapers and sandboxed files may have no readable still image.
fn fallback() -> Retained<NSImage> {
    let draw = block2::RcBlock::new(|rect: NSRect| {
        let base = NSColor::windowBackgroundColor();
        let accent = base
            .blendedColorWithFraction_ofColor(0.35, &NSColor::controlAccentColor())
            .unwrap_or_else(|| base.clone());
        if let Some(gradient) =
            NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &base, &accent)
        {
            gradient.drawInRect_angle(rect, 35.0);
        }
        Bool::YES
    });
    NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(128.0, 128.0), false, &draw)
}
