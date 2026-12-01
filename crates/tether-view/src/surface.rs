//! A GPU terminal surface over a native layer or window.
//!
//! The window is a pointer-sized handle, never a UI toolkit type (spec §8,
//! §14). The frame is the same [`ScreenFrame`] a session returns — one
//! contract.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use tether_core::ScreenFrame;
use tether_render::{FontMetrics, Overlay, Palette, RenderError, SurfaceSize, TerminalRenderer};

use crate::frame::frame_of;

fn not_ready() -> RenderError {
    RenderError::Surface("surface not ready or closed".into())
}

/// Fonts and size asked for before the renderer exists.
struct Deferred {
    fonts: Option<(String, String)>,
    size: Option<(u32, u32)>,
}

/// A GPU terminal surface.
///
/// Toolkit-free at the boundary: it takes a window handle and a
/// [`ScreenFrame`], and paints.
pub struct RenderSurface {
    inner: Mutex<Option<TerminalRenderer>>,
    attachment: Mutex<Option<tether_render::NativeAttachment>>,
    closed: AtomicBool,
    /// Fonts and size asked for before the renderer exists. Applied when
    /// `initialize` stores it, so an early call is not dropped.
    deferred: Mutex<Deferred>,
    /// See [`RenderSurface::set_cell_background_opacity`].
    cell_background_opacity: Mutex<f32>,
    /// See [`RenderSurface::set_grid_padding`].
    grid_padding: Mutex<Option<f32>>,
    /// See [`RenderSurface::set_veil`].
    veil: Mutex<f32>,
}

fn apply_deferred(renderer: &mut TerminalRenderer, deferred: &Deferred) {
    if let Some((primary, wide)) = &deferred.fonts {
        renderer.set_fonts(primary.clone(), wide.clone());
    }
    if let Some((width, height)) = deferred.size {
        renderer.resize(SurfaceSize { width, height });
    }
}

impl RenderSurface {
    /// Capture a Win32 `HWND` on the thread that owns it, presented through
    /// DirectComposition. No device work is performed until initialize() is
    /// awaited. The window must outlive this surface; `hwnd` is a
    /// pointer-sized integer, not a toolkit type.
    pub fn from_hwnd(hwnd: u64) -> Result<Arc<Self>, RenderError> {
        // SAFETY: the host keeps its window through initialization
        // cancellation and until close() has dropped all render state.
        let attachment = unsafe { tether_render::NativeAttachment::hwnd(hwnd as isize) }?;
        Ok(Self::attached(attachment))
    }

    /// Capture the host-owned CAMetalLayer on the native main thread.
    /// No device work is performed until initialize() is awaited.
    pub fn from_metal_layer(layer: u64) -> Result<Arc<Self>, RenderError> {
        // SAFETY: the native facade retains its layer through initialization
        // cancellation and until close() has dropped all render state.
        let attachment = unsafe { tether_render::NativeAttachment::metal_layer(layer) }?;
        Ok(Self::attached(attachment))
    }

    fn attached(attachment: tether_render::NativeAttachment) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(None),
            attachment: Mutex::new(Some(attachment)),
            closed: AtomicBool::new(false),
            deferred: Mutex::new(Deferred { fonts: None, size: None }),
            cell_background_opacity: Mutex::new(1.0),
            grid_padding: Mutex::new(None),
            veil: Mutex::new(0.0),
        })
    }
    pub async fn initialize(&self, width: u32, height: u32) -> Result<(), RenderError> {
        let attachment = self
            .attachment
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .ok_or_else(|| RenderError::Surface("surface already initialized or closed".into()))?;
        let mut renderer = attachment.initialize(SurfaceSize { width, height }).await?;
        // Same order as set_fonts and resize: deferred, then the renderer.
        let deferred = self.deferred.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut inner = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.closed.load(Ordering::Acquire) {
            return Err(RenderError::Surface("surface closed during initialization".into()));
        }
        apply_deferred(&mut renderer, &deferred);
        *inner = Some(renderer);
        Ok(())
    }

    /// Stop native scheduling before calling. In-flight initialization observes
    /// cancellation and drops its renderer before returning to the native host.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
        self.attachment.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
    }

    /// How opaque a program's own cell backgrounds are drawn while the
    /// palette's background is see-through: a consumer drawing on glass
    /// passes its window opacity. Colours close to the background become the
    /// background. `1.0`, the default, draws them solid.
    pub fn set_cell_background_opacity(&self, opacity: f32) {
        let value = if opacity.is_finite() { opacity.clamp(0.0, 1.0) } else { 1.0 };
        *self.cell_background_opacity.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) =
            value;
    }

    /// The least margin at the sides of the grid, in physical pixels, drawn
    /// by the surface itself: the grid is centred across what that margin
    /// leaves and rests on the bottom edge, so a status line meets the
    /// window. Each edge cell's background carries on to the surface's edge,
    /// so a program that paints its own background is not framed by the
    /// page's. A negative value, the default, leaves the grid at the corner
    /// for a consumer that lays out its own margin.
    pub fn set_grid_padding(&self, padding: f32) {
        let value = (padding.is_finite() && padding >= 0.0).then_some(padding);
        *self.grid_padding.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = value;
    }

    /// How much of the page lies over each frame drawn from now on: a
    /// screen faded as the last of a session. 0, the default, for none.
    pub fn set_veil(&self, veil: f32) {
        *self.veil.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = veil;
    }

    pub fn set_fonts(&self, primary: String, wide: String) {
        let mut deferred = self.deferred.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        deferred.fonts = Some((primary.clone(), wide.clone()));
        let mut guard = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(renderer) = guard.as_mut() {
            renderer.set_fonts(primary, wide);
        }
    }

    pub fn resize(&self, width: u32, height: u32) {
        let mut deferred = self.deferred.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        deferred.size = Some((width, height));
        let mut guard = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(renderer) = guard.as_mut() {
            renderer.resize(SurfaceSize { width, height });
        }
    }

    /// Measures the monospaced face this surface will draw with.
    pub fn measure(&self, size: f32) -> Result<FontMetrics, RenderError> {
        let mut guard = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let renderer = guard.as_mut().ok_or_else(not_ready)?;
        renderer.measure(size)
    }

    /// Draws one frame with the consumer's palette and whatever the pointer
    /// is doing (selection, link underlines — spec §14, Decisions/0015).
    ///
    /// `font_size` is physical pixels, the same unit [`RenderSurface::measure`] uses.
    /// `None` rebuilds every row. An empty list updates the caret and pointer only.
    ///
    /// `Ok(true)` is a presented frame. `Ok(false)` means the compositor
    /// skipped the acquire: keep the damage and draw again. It is not a
    /// failure.
    pub fn draw_update(
        &self,
        frame: ScreenFrame,
        mut palette: Palette,
        overlay: Option<Overlay>,
        font_size: f32,
        dirty_rows: Option<Vec<u32>>,
    ) -> Result<bool, RenderError> {
        #[cfg(feature = "diagnostics")]
        let _native_span = tether_render::diagnostics::Span::new("native_draw_ms");
        let mut guard = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let renderer = guard.as_mut().ok_or_else(not_ready)?;
        #[cfg(feature = "diagnostics")]
        let conversion_started = std::time::Instant::now();
        let frame = frame_of(frame);
        renderer.set_padding(
            *self.grid_padding.lock().unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        renderer.set_veil(*self.veil.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
        palette.cell_background_opacity =
            *self.cell_background_opacity.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let overlay = overlay.unwrap_or_default();
        #[cfg(feature = "diagnostics")]
        tether_render::diagnostics::record(
            "frame_conversion_ms",
            conversion_started.elapsed().as_secs_f64() * 1000.0,
        );
        renderer.draw_update(&frame, &palette, &overlay, font_size, dirty_rows.as_deref())
    }
}
