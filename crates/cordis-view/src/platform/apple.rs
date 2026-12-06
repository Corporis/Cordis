//! The terminal's child surface on a Mac and an iPhone.
//!
//! The surface is a `CAMetalLayer` added as a sublayer of GPUI's own layer:
//! its `NSView`'s on a Mac, its `UIView`'s on an iPhone. Everything after
//! finding that layer is Core Animation, the same on both.
//! A layer takes no events, so keys and the pointer still reach GPUI, and
//! the layer sits above GPUI's drawing inside the view's bounds. What the
//! host draws over those bounds is the exception: the layer leaves a hole
//! there (`reveal`).

use std::cell::{Cell, RefCell};

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGMutablePath, CGPath};
use objc2_quartz_core::{CALayer, CAMetalLayer, CAShapeLayer, CATransaction, kCAFillRuleEvenOdd};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use std::sync::Arc;

use cordis_render::RenderError;

use super::apple_preedit::Preedit;
use super::clip_hole;
use crate::RenderSurface;
use crate::model::grid::Area;

/// One terminal's drawing surface inside a GPUI window: made on the main
/// thread for that window, and handed to `TerminalView::new`, which places
/// it at the view's bounds from then on.
pub struct ChildSurface {
    layer: Retained<CAMetalLayer>,
    parent: Retained<CALayer>,
    preedit: Preedit,
    placement: Cell<Option<Placement>>,
    mask: RefCell<Option<(CGRect, Vec<CGRect>)>>,
    /// Drawn over glass: the window shows through the grid's background.
    translucent: Cell<bool>,
}

#[derive(Clone, Copy, PartialEq)]
struct Placement {
    frame: CGRect,
    scale: f64,
    hidden: bool,
}

impl ChildSurface {
    /// A surface in `window`, hidden until a view places it. Main thread
    /// only, which is where GPUI runs. An error is a window this platform
    /// cannot draw a terminal into.
    pub fn attach(window: &gpui::Window) -> Result<Self, String> {
        MainThreadMarker::new().ok_or("terminal layer off the main thread")?;
        let parent = content_layer(window)?;
        let layer = CAMetalLayer::new();
        layer.setOpaque(true);
        layer.setHidden(true);
        parent.addSublayer(&layer);
        let preedit = Preedit::new(&layer);
        Ok(Self {
            layer,
            parent,
            preedit,
            placement: Cell::new(None),
            mask: RefCell::new(None),
            translucent: Cell::new(false),
        })
    }

    /// Glass shows through the grid's background, or the layer is opaque.
    pub(crate) fn set_translucent(&self, translucent: bool) {
        if self.translucent.replace(translucent) == translucent {
            return;
        }
        self.layer.setOpaque(!translucent && self.mask.borrow().is_none());
    }

    /// A surface over the layer, not yet initialized. The layer is retained
    /// here until this value drops, after the surface is closed.
    pub(crate) fn render_surface(&self) -> Result<Arc<RenderSurface>, RenderError> {
        RenderSurface::from_metal_layer(Retained::as_ptr(&self.layer) as u64)
    }

    pub(crate) fn prepare_draw(&self) {
        // Surface configuration can disable this. Acquiring a drawable must
        // be allowed to return when the compositor has none.
        self.layer.setAllowsNextDrawableTimeout(true);
        // Metal clears this tag on surface configuration. An untagged child
        // layer on macOS presents our sRGB bytes in the monitor's own profile.
        #[cfg(target_os = "macos")]
        if self.layer.colorspace().is_none() {
            let srgb = objc2_app_kit::NSColorSpace::sRGBColorSpace();
            self.layer.setColorspace(srgb.CGColorSpace().as_deref());
        }
        if self.mask.borrow().is_some() && self.layer.isOpaque() {
            self.layer.setOpaque(false);
        }
    }

    /// Whether the layer is on screen.
    pub(crate) fn shown(&self) -> bool {
        self.placement.get().is_some_and(|placement| !placement.hidden)
    }

    /// `rect` is in points from the top left of the window's content view.
    pub(crate) fn place(&self, rect: Area, scale: f32, visible: bool) {
        let bounds = self.parent.bounds();
        let y = if top_down(&self.parent) {
            rect.y as f64
        } else {
            bounds.size.height - (rect.y + rect.height) as f64
        };
        let frame = CGRect::new(
            CGPoint::new(rect.x as f64, y),
            CGSize::new(rect.width as f64, rect.height as f64),
        );
        let next = Placement {
            frame,
            scale: f64::from(scale),
            hidden: !visible || rect.width <= 0.0 || rect.height <= 0.0,
        };
        let previous = self.placement.get();
        if previous == Some(next) {
            return;
        }
        CATransaction::begin();
        // A layer animates every property change by default; the terminal should not slide.
        CATransaction::setDisableActions(true);
        if previous.is_none_or(|old| old.frame != next.frame) {
            self.layer.setFrame(next.frame);
        }
        if previous.is_none_or(|old| old.scale != next.scale) {
            self.layer.setContentsScale(next.scale);
        }
        if previous.is_none_or(|old| old.hidden != next.hidden) {
            self.layer.setHidden(next.hidden);
        }
        CATransaction::commit();
        self.placement.set(Some(next));
    }

    /// `holes` are in the same top-left points as [`Self::place`], and do
    /// not overlap. None lets the surface cover its whole frame again.
    pub(crate) fn reveal(&self, terminal: Area, holes: &[Area]) {
        let bounds = self.layer.bounds();
        let flipped = top_down(&self.layer);
        let local: Vec<CGRect> = holes
            .iter()
            .filter_map(|hole| local_hole(terminal, *hole, bounds.size.height, flipped))
            .collect();
        let next = (!local.is_empty()).then_some((bounds, local));
        if *self.mask.borrow() == next {
            return;
        }
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        match &next {
            Some((bounds, local)) => self.cut(*bounds, local),
            None => {
                // SAFETY: clearing the mask leaves no layer cycle.
                unsafe { self.layer.setMask(None) };
                self.layer.setOpaque(!self.translucent.get());
            }
        }
        self.mask.replace(next);
        CATransaction::commit();
    }

    /// Masks out each of `local` from `bounds`, inside an open transaction.
    /// Even-odd: rects that overlapped would close their overlap again.
    fn cut(&self, bounds: CGRect, local: &[CGRect]) {
        let path = CGMutablePath::new();
        // SAFETY: every rect is finite, the path is the one just created, and a
        // mutable path is a path.
        let drawn = unsafe {
            CGMutablePath::add_rect(Some(&path), std::ptr::null(), bounds);
            for hole in local {
                CGMutablePath::add_rect(Some(&path), std::ptr::null(), *hole);
            }
            &*std::ptr::from_ref(&*path).cast::<CGPath>()
        };
        let mask = CAShapeLayer::new();
        mask.setFrame(bounds);
        // SAFETY: the fill-rule constant is a process-lifetime string.
        mask.setFillRule(unsafe { kCAFillRuleEvenOdd });
        mask.setPath(Some(drawn));
        self.layer.setOpaque(false);
        // SAFETY: `mask` is a fresh layer, not already in this tree.
        unsafe { self.layer.setMask(Some(&mask)) };
    }

    /// The input method's composing text at `caret`, in this terminal's
    /// points from its top left. Empty hides it.
    pub(crate) fn preedit(&self, marked: &str, caret: Area, row: f32, scale: f32) {
        self.preedit.show(&self.layer, marked, caret, row, scale);
    }

    /// Off screen, keeping its size; uncovered for when it comes back.
    pub(crate) fn hide(&self) {
        if let Some(mut placement) = self.placement.get() {
            if placement.hidden {
                return;
            }
            placement.hidden = true;
            self.placement.set(Some(placement));
        }
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.layer.setHidden(true);
        CATransaction::commit();
        self.reveal(Area::default(), &[]);
    }
}

/// The layer of GPUI's content view of `window`.
fn content_layer(window: &gpui::Window) -> Result<Retained<CALayer>, String> {
    let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
    let view: std::ptr::NonNull<std::ffi::c_void> = match handle.as_raw() {
        #[cfg(target_os = "macos")]
        RawWindowHandle::AppKit(appkit) => appkit.ns_view,
        #[cfg(target_os = "ios")]
        RawWindowHandle::UiKit(uikit) => uikit.ui_view,
        _ => return Err("not a GPUI window on this platform".to_owned()),
    };
    // SAFETY: GPUI hands out its live content view for as long as the window
    // exists, and both `NSView` and `UIView` answer `layer` with an optional
    // retained `CALayer`.
    let layer: Option<Retained<CALayer>> =
        unsafe { objc2::msg_send![view.cast::<objc2::runtime::AnyObject>().as_ref(), layer] };
    layer.ok_or_else(|| "GPUI view has no layer".to_owned())
}

/// Whether `layer` counts its points from the top. A layer's natural origin
/// is the bottom left on a Mac and the top left on an iPhone; a flipped one
/// counts from the other side.
pub(super) fn top_down(layer: &CALayer) -> bool {
    cfg!(target_os = "ios") != layer.isGeometryFlipped()
}

impl Drop for ChildSurface {
    fn drop(&mut self) {
        self.layer.removeFromSuperlayer();
    }
}

/// The part of `hole` that lies on `terminal`, in the layer's own points.
fn local_hole(terminal: Area, hole: Area, layer_height: f64, flipped: bool) -> Option<CGRect> {
    let hole = clip_hole(terminal, hole)?;
    let h = f64::from(hole.height);
    let from_top = f64::from(hole.y);
    let y = if flipped { from_top } else { layer_height - (from_top + h) };
    Some(CGRect::new(CGPoint::new(f64::from(hole.x), y), CGSize::new(f64::from(hole.width), h)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hole_is_the_part_of_the_cover_on_the_terminal_in_layer_points() {
        let terminal = Area { x: 100.0, y: 50.0, width: 400.0, height: 300.0 };
        let cover = Area { x: 0.0, y: 0.0, width: 200.0, height: 100.0 };
        let hole = local_hole(terminal, cover, 300.0, true).unwrap();
        assert_eq!((hole.origin.x, hole.origin.y), (0.0, 0.0));
        assert_eq!((hole.size.width, hole.size.height), (101.0, 51.0));
        // Unflipped, the same hole counts from the bottom.
        let hole = local_hole(terminal, cover, 300.0, false).unwrap();
        assert_eq!(hole.origin.y, 249.0);
        let apart = Area { x: 600.0, ..cover };
        assert!(local_hole(terminal, apart, 300.0, true).is_none());
    }
}
