//! Placing the surface, starting it, fitting the grid, and drawing.
//!
//! The order: capture the layer on the main
//! thread, initialize the device asynchronously, then measure, fit and draw.
//! Sizes handed to the renderer are physical pixels.

use std::sync::Arc;

use cordis_core::ScreenFrame;
use cordis_core::terminal::ScreenSize;
use cordis_render::{CellSpan, FontMetrics, Overlay, RenderError};
use gpui::{Bounds, Context, Hitbox, Pixels, Window};

use super::{TerminalEvent, TerminalView};
use crate::model::grid::Area;
use crate::model::screen::{apply_update, selection_holds};
use crate::{Fonts, RenderSurface};

impl TerminalView {
    /// Lays the surface over `bounds`, in window points. Starts a surface
    /// the first time the view has a size.
    pub(super) fn place(
        &mut self,
        bounds: Bounds<Pixels>,
        pixels: (u32, u32),
        hitbox: Hitbox,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow_window(window, cx);
        let scale = window.scale_factor();
        let area = Area::from(bounds);
        let visible = window.is_visible() && pixels.0 > 0 && pixels.1 > 0;
        #[cfg(windows)]
        let visible = visible && self.layer.parent_visible();
        let reappeared = visible && !self.layer.shown();
        self.layer.place(area, scale, visible);
        self.bounds = bounds;
        self.layer.reveal(area, &self.holes());
        self.hitbox = Some(hitbox);
        if !visible {
            return;
        }
        if reappeared {
            self.hover_cell = None;
            self.hovered = None;
            // The compositor may be available again even at the same size.
            #[cfg(windows)]
            if self.surface.is_none() {
                self.retry.reset();
            }
        }
        let metrics_changed = self.grid.scale != scale || self.remeasure;
        self.grid.scale = scale;
        let resized = pixels != self.grid.pixels;
        self.grid.pixels = pixels;
        match self.surface.clone() {
            Some(surface) => {
                self.refit(&surface, resized, metrics_changed, reappeared);
                self.retry_skipped(cx);
            }
            None => {
                #[cfg(windows)]
                {
                    self.retry_skipped(cx);
                    if self.retrying {
                        return;
                    }
                }
                self.start(cx);
            }
        }
    }

    fn refit(
        &mut self,
        surface: &Arc<RenderSurface>,
        resized: bool,
        metrics_changed: bool,
        reappeared: bool,
    ) {
        if metrics_changed {
            surface.set_grid_padding(self.style.padding * self.grid.scale);
            self.grid.metrics = self.measure(surface);
            self.grid.padding = self.style.padding;
            self.remeasure = false;
        }
        if resized {
            surface.resize(self.grid.pixels.0, self.grid.pixels.1);
        }
        if resized || metrics_changed {
            self.fit();
        }
        self.full_redraw |= resized || metrics_changed || reappeared;
        if self.full_redraw {
            self.draw();
        }
    }

    /// A surface over the layer, initialized off the window's thread.
    fn start(&mut self, cx: &mut Context<Self>) {
        let (width, height) = self.grid.pixels;
        if self.starting || !self.retry.may_try(self.grid.pixels, self.grid.scale) {
            return;
        }
        let surface = match self.layer.render_surface() {
            Ok(surface) => surface,
            Err(error) => return self.surface_failed(&error, cx),
        };
        self.starting = true;
        #[cfg(windows)]
        let requested = (self.grid.pixels, self.grid.scale);
        cx.spawn(async move |this, cx| {
            let started = surface.initialize(width, height).await;
            let kept = surface.clone();
            let delivered = this.update(cx, |view, cx| {
                view.started(
                    kept,
                    started,
                    #[cfg(windows)]
                    requested,
                    cx,
                )
            });
            if delivered.is_err() {
                surface.close();
            }
        })
        .detach();
    }

    pub(super) fn started(
        &mut self,
        surface: Arc<RenderSurface>,
        started: Result<(), RenderError>,
        #[cfg(windows)] requested: ((u32, u32), f32),
        cx: &mut Context<Self>,
    ) {
        self.starting = false;
        match started {
            Ok(()) => {
                self.ready(surface);
                self.draw();
                self.retry_skipped(cx);
            }
            Err(error) => {
                surface.close();
                #[cfg(windows)]
                if requested != (self.grid.pixels, self.grid.scale) || !self.layer.shown() {
                    // This attempt no longer describes the surface we need.
                    cx.notify();
                    return;
                }
                self.surface_failed(&error, cx);
            }
        }
    }

    /// Report a failure once until the surface can be tried again.
    pub(super) fn surface_failed(&mut self, error: &RenderError, cx: &mut Context<Self>) {
        eprintln!("cordis-view: surface: {error}");
        self.retry.failed(self.grid.pixels, self.grid.scale);
        cx.emit(TerminalEvent::SurfaceFailed(error.to_string()));
    }

    #[cfg(windows)]
    pub(super) fn surface_lost(&mut self, error: RenderError) {
        if let Some(surface) = self.surface.take() {
            surface.close();
            self.full_redraw = true;
            self.lost_surface = Some(error);
            self.skipped = true;
        }
    }

    /// The surface finished initializing.
    fn ready(&mut self, surface: Arc<RenderSurface>) {
        apply_fonts(&surface, &self.style.fonts);
        surface.set_veil(self.veil());
        surface.set_grid_padding(self.style.padding * self.grid.scale);
        self.grid.padding = self.style.padding;
        self.remeasure = false;
        surface.resize(self.grid.pixels.0, self.grid.pixels.1);
        if let Some(metrics) = self.measure(&surface) {
            self.grid.metrics = Some(metrics);
        }
        self.surface = Some(surface);
        self.apply_glass();
        self.fit();
    }

    /// The cell at this size in the chosen faces. A face that cannot be
    /// measured — a file removed, a face the catalogue dropped — gives way
    /// to the renderer's own, so the terminal still has a grid.
    fn measure(&mut self, surface: &Arc<RenderSurface>) -> Option<FontMetrics> {
        let size = self.font_pixels();
        match surface.measure(size) {
            Ok(metrics) => return Some(metrics),
            Err(error) if self.style.fonts != Fonts::default() => {
                eprintln!("cordis-view: chosen font: {error}; drawing in the renderer's own");
            }
            Err(error) => {
                eprintln!("cordis-view: measure: {error}");
                return None;
            }
        }
        self.style.fonts = Fonts::default();
        apply_fonts(surface, &self.style.fonts);
        surface.measure(size).map_err(|error| eprintln!("cordis-view: measure: {error}")).ok()
    }

    fn font_pixels(&self) -> f32 {
        self.style.font_points * self.grid.scale
    }

    /// On macOS, vibrancy belongs to the backdrop. Keep colored terminal
    /// cells opaque so compositing the window preserves ANSI and RGB fills.
    pub(super) fn apply_glass(&self) {
        self.layer.set_translucent(self.style.glass.is_some());
        #[cfg(not(target_os = "macos"))]
        if let Some(surface) = &self.surface {
            surface.set_cell_background_opacity(self.style.glass.unwrap_or(1.0));
        }
    }

    /// The grid the surface fits, told to both halves of the session.
    fn fit(&mut self) {
        let Some(size) = self.grid.fitted() else { return };
        let cell =
            self.grid.metrics.as_ref().map(|metrics| {
                [metrics.cell_width.round() as u32, metrics.line_height.round() as u32]
            });
        if size == self.grid.size && cell == self.grid.cell {
            return;
        }
        self.grid.size = size;
        self.grid.cell = cell;
        if let Err(error) = self.session.fit(ScreenSize::new(size.0, size.1), cell) {
            eprintln!("cordis-view: resize: {error}");
        }
    }

    /// Draws the session's current screen.
    pub(super) fn draw(&mut self) {
        if self.remeasure {
            return;
        }
        let Some(surface) = self.surface.clone().filter(|_| self.layer.shown()) else { return };
        let highlighted = self.selection.and_then(|_| self.frame.clone());
        let dirty = apply_update(&mut self.frame, self.session.update());
        let frame = self.frame.take().unwrap_or_else(|| self.session.frame());
        // A selection is cells of the viewport. Once they hold other text —
        // new output, a scroll, another width — it would highlight and copy that.
        if let Some(chosen) = self.selection
            && !highlighted.is_some_and(|before| selection_holds(&before, &frame, chosen))
        {
            self.selection = None;
        }
        if dirty.as_ref().is_none_or(|rows| !rows.is_empty()) {
            self.hovered = self.hover_cell.and_then(|cell| self.link_at_cell(cell));
        }
        // Labels are on the screen they were made for: new text there ends them.
        if self.picking.is_some()
            && dirty.as_ref().is_none_or(|rows| !rows.is_empty())
            && !self.full_redraw
        {
            self.picking = None;
            self.full_redraw = true;
        }
        let overlay = self.overlay(&frame);
        self.frame = Some(frame.clone());
        let frame = match &self.picking {
            Some(picking) => crate::hints::labelled(&frame, &picking.hints),
            None => frame,
        };
        // Marks of a search move with output and scrolling: all rows are drawn.
        let dirty =
            if self.full_redraw || self.finding || self.picking.is_some() { None } else { dirty };
        self.layer.prepare_draw();
        let palette = self.style.render_palette();
        match surface.draw_update(frame, palette, overlay, self.font_pixels(), dirty) {
            Ok(presented) => {
                self.full_redraw = !presented;
                self.skipped = !presented;
                #[cfg(windows)]
                if presented {
                    self.retry.reset();
                }
            }
            #[cfg(windows)]
            Err(error @ RenderError::SurfaceLost(_)) => self.surface_lost(error),
            Err(error) => {
                self.full_redraw = true;
                eprintln!("cordis-view: draw: {error}");
            }
        }
    }

    /// The selection, as the renderer tints it (`TerminalSurface.renderOverlay`),
    /// and the hovered link's underline.
    fn overlay(&self, frame: &ScreenFrame) -> Option<Overlay> {
        let selection = self.selection.and_then(|chosen| super::handles::ends(chosen, frame));
        let underlines: Vec<CellSpan> = self
            .hovered
            .iter()
            .flat_map(|link| &link.spans)
            .map(|span| CellSpan {
                row: span.row.into(),
                start: span.start.into(),
                end: span.end.into(),
            })
            .collect();
        if selection.is_none() && underlines.is_empty() && !self.finding && self.picking.is_none() {
            return None;
        }
        let (selection_color, link_color) = self.style.overlay_colors();
        // On a touch screen a selection is changed by its handles.
        let handles =
            (super::handles::TOUCH && selection.is_some()).then(|| selection_color.with_alpha(1.0));
        let mut overlay = Overlay {
            selection,
            link_underlines: underlines,
            selection_color,
            link_color,
            handles,
            ..Overlay::default()
        };
        self.mark_found(&mut overlay);
        if let Some(picking) = &self.picking {
            overlay.found = picking
                .hints
                .iter()
                .map(|hint| CellSpan {
                    row: hint.row.into(),
                    start: hint.start.into(),
                    end: hint.end.into(),
                })
                .collect();
            (overlay.found_color, _) = self.style.found_colors();
        }
        Some(overlay)
    }

    /// The cursor's cell, in this view's points from its top left.
    pub(super) fn caret(&self) -> Option<Area> {
        let frame = self.frame.as_ref()?;
        self.grid.cell_area(frame.cursor_row, frame.cursor_column)
    }
}

pub(super) fn apply_fonts(surface: &RenderSurface, fonts: &Fonts) {
    surface.set_fonts(fonts.primary.clone(), fonts.wide.clone());
}
