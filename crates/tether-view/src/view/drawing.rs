//! Placing the surface, starting it, fitting the grid, and drawing.
//!
//! The order: capture the layer on the main
//! thread, initialize the device asynchronously, then measure, fit and draw.
//! Sizes handed to the renderer are physical pixels.

use std::sync::Arc;

use gpui::{Bounds, Context, Hitbox, Pixels, Window};
use tether_core::ScreenFrame;
use tether_core::terminal::ScreenSize;
use tether_render::{Cell, CellSpan, FontMetrics, Overlay, RenderError};

use super::{TerminalEvent, TerminalView};
use crate::model::grid::Area;
use crate::model::screen::{apply_update, selection_holds};
use crate::{Fonts, RenderSurface, selection};

impl TerminalView {
    /// Lays the surface over `bounds`, in window points. Starts a surface
    /// the first time the view has a size.
    pub(super) fn place(
        &mut self,
        bounds: Bounds<Pixels>,
        hitbox: Hitbox,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow_window(window, cx);
        let scale = window.scale_factor();
        let area = area(bounds);
        let pixels = ((area.width * scale).round() as u32, (area.height * scale).round() as u32);
        let visible = window.is_visible() && pixels.0 > 0 && pixels.1 > 0;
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
            None => self.start(cx),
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
        cx.spawn(async move |this, cx| {
            let started = surface.initialize(width, height).await;
            let kept = surface.clone();
            if this.update(cx, |view, cx| view.started(kept, started, cx)).is_err() {
                surface.close();
            }
        })
        .detach();
    }

    fn started(
        &mut self,
        surface: Arc<RenderSurface>,
        started: Result<(), RenderError>,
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
                self.surface_failed(&error, cx);
            }
        }
    }

    /// Said once, and not tried again at this size.
    fn surface_failed(&mut self, error: &RenderError, cx: &mut Context<Self>) {
        eprintln!("tether-view: surface: {error}");
        self.retry.failed(self.grid.pixels, self.grid.scale);
        cx.emit(TerminalEvent::SurfaceFailed(error.to_string()));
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
                eprintln!("tether-view: chosen font: {error}; drawing in the renderer's own");
            }
            Err(error) => {
                eprintln!("tether-view: measure: {error}");
                return None;
            }
        }
        self.style.fonts = Fonts::default();
        apply_fonts(surface, &self.style.fonts);
        surface.measure(size).map_err(|error| eprintln!("tether-view: measure: {error}")).ok()
    }

    fn font_pixels(&self) -> f32 {
        self.style.font_points * self.grid.scale
    }

    /// See-through over glass, with a program's own backgrounds drawn at
    /// the glass's opacity; opaque otherwise.
    pub(super) fn apply_glass(&self) {
        self.layer.set_translucent(self.style.glass.is_some());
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
            eprintln!("tether-view: resize: {error}");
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
            }
            Err(error) => {
                self.full_redraw = true;
                eprintln!("tether-view: draw: {error}");
            }
        }
    }

    /// The selection, as the renderer tints it (`TerminalSurface.renderOverlay`),
    /// and the hovered link's underline.
    fn overlay(&self, frame: &ScreenFrame) -> Option<Overlay> {
        let spans =
            self.selection.map(|chosen| selection::spans(chosen, frame)).unwrap_or_default();
        let selection = match (spans.first(), spans.last()) {
            (Some(first), Some(last)) => Some((
                Cell { column: first.start as u32, row: first.row as u32 },
                Cell { column: (last.end - 1) as u32, row: last.row as u32 },
            )),
            _ => None,
        };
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
        let mut overlay = Overlay {
            selection,
            link_underlines: underlines,
            selection_color,
            link_color,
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

/// `bounds`, as the plain rectangle the surface and the grid take.
pub(super) fn area(bounds: Bounds<Pixels>) -> Area {
    Area {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        width: f32::from(bounds.size.width),
        height: f32::from(bounds.size.height),
    }
}
