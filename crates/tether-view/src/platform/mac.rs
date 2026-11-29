//! The terminal's child surface on a Mac.
//!
//! The surface is a `CAMetalLayer` added as a sublayer of GPUI's own layer.
//! A layer takes no events, so keys and the pointer still reach GPUI, and
//! the layer sits above GPUI's drawing inside the view's bounds. What the
//! host draws over those bounds is the exception: the layer leaves a hole
//! there (`reveal`).

use std::cell::{Cell, RefCell};

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::NSView;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGMutablePath, CGPath};
use objc2_quartz_core::{CALayer, CAMetalLayer, CAShapeLayer, CATransaction, kCAFillRuleEvenOdd};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::mac_preedit::Preedit;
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
        let view = content_view(window)?;
        let parent = view.layer().ok_or("GPUI view has no layer")?;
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

    /// The `CAMetalLayer` pointer `RenderSurface::from_metal_layer` takes.
    /// Retained here until this value drops, after the surface is closed.
    pub(crate) fn handle(&self) -> u64 {
        Retained::as_ptr(&self.layer) as u64
    }

    pub(crate) fn prepare_draw(&self) {
        // Surface configuration can disable this. Acquiring a drawable must
        // be allowed to return when the compositor has none.
        self.layer.setAllowsNextDrawableTimeout(true);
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
        let y = if self.parent.isGeometryFlipped() {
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
        let flipped = self.layer.isGeometryFlipped();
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

/// GPUI's content view of `window`.
fn content_view(window: &gpui::Window) -> Result<&NSView, String> {
    let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return Err("not an AppKit window".to_owned());
    };
    // SAFETY: GPUI hands out its live content view for as long as the window exists.
    Ok(unsafe { appkit.ns_view.cast().as_ref() })
}

impl Drop for ChildSurface {
    fn drop(&mut self) {
        self.layer.removeFromSuperlayer();
    }
}

/// The part of `hole` that lies on `terminal`, in the layer's own points.
/// A point of slack, so a device-pixel border does not leave a sliver of
/// terminal over the hole's edge.
fn local_hole(terminal: Area, hole: Area, layer_height: f64, flipped: bool) -> Option<CGRect> {
    const PAD: f32 = 1.0;
    let hole = Area {
        x: hole.x - PAD,
        y: hole.y - PAD,
        width: hole.width + PAD * 2.0,
        height: hole.height + PAD * 2.0,
    };
    let x0 = terminal.x.max(hole.x);
    let y0 = terminal.y.max(hole.y);
    let x1 = (terminal.x + terminal.width).min(hole.x + hole.width);
    let y1 = (terminal.y + terminal.height).min(hole.y + hole.height);
    let width = x1 - x0;
    let height = y1 - y0;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let from_top = f64::from(y0 - terminal.y);
    let h = f64::from(height);
    let y = if flipped { from_top } else { layer_height - (from_top + h) };
    Some(CGRect::new(CGPoint::new(f64::from(x0 - terminal.x), y), CGSize::new(f64::from(width), h)))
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
