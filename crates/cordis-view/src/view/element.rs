//! The element a terminal view's surface sits in.
//!
//! Laying it out places the surface at its bounds. Painting it gives the
//! input method the view, and listens to the pointer across the window: a
//! drag that leaves the terminal still moves and ends there.
//!
//! The surface is a native layer, which GPUI cannot unmount. So each
//! placement keeps a [`Mount`] in the element's state across frames; GPUI
//! drops the state of an element a frame did not draw, and the mount hides
//! the surface as it goes.

use std::cell::Cell;
use std::panic::Location;
use std::rc::Rc;

use gpui::{
    App, Bounds, DispatchPhase, Element, ElementId, ElementInputHandler, Entity, GlobalElementId,
    Hitbox, HitboxBehavior, InspectorElementId, LayoutId, MouseMoveEvent, MouseUpEvent, Pixels,
    Style, Window, relative,
};

use super::TerminalView;
use crate::platform::ChildSurface;

/// The surface's slot in a view: the whole view.
pub(super) struct SurfaceSlot {
    view: Entity<TerminalView>,
}

impl SurfaceSlot {
    pub(super) fn new(view: Entity<TerminalView>) -> Self {
        Self { view }
    }
}

/// The surface stays on screen while the element that placed it is drawn.
pub(super) struct Mount {
    layer: Rc<ChildSurface>,
    /// The current placement's number. A placement GPUI dropped after a
    /// newer one began leaves the surface alone.
    current: Rc<Cell<u64>>,
    number: u64,
}

impl Drop for Mount {
    fn drop(&mut self) {
        if self.current.get() == self.number {
            self.layer.hide();
        }
    }
}

impl TerminalView {
    fn mount(&self) -> Mount {
        let number = self.mounts.get() + 1;
        self.mounts.set(number);
        Mount { layer: self.layer.clone(), current: self.mounts.clone(), number }
    }
}

impl Element for SurfaceSlot {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some("terminal-surface".into())
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        let scale = window.scale_factor();
        let area = crate::model::grid::Area::from(bounds);
        #[cfg(windows)]
        let (area, pixels) = ChildSurface::grid_geometry(area, scale);
        #[cfg(windows)]
        let bounds = Bounds::new(
            gpui::point(gpui::px(area.x), gpui::px(area.y)),
            gpui::size(gpui::px(area.width), gpui::px(area.height)),
        );
        #[cfg(not(windows))]
        let pixels = ((area.width * scale).round() as u32, (area.height * scale).round() as u32);
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        if let Some(id) = id {
            let view = self.view.read(cx);
            window.with_element_state(id, |mount: Option<Mount>, _| {
                ((), mount.unwrap_or_else(|| view.mount()))
            });
        }
        let placed = hitbox.clone();
        self.view.update(cx, |view, cx| view.place(bounds, pixels, placed, window, cx));
        hitbox
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _layout: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.view.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(hitbox.bounds, self.view.clone()), cx);
        let (view, over) = (self.view.clone(), hitbox.clone());
        // The capture phase: whatever is drawn on top, a drag still hears its moves.
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture {
                let hovered = over.is_hovered(window);
                view.update(cx, |view, cx| view.mouse_moved(event, hovered, cx));
            }
        });
        let view = self.view.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                view.update(cx, |view, cx| view.mouse_up(event, cx));
            }
        });
    }
}
