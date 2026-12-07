//! The Windows form's focus bounds and scroll position.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use cordis_ui::Chrome;
use gpui::{
    AnyElement, App, Bounds, Context, Element, ElementId, FocusHandle, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Window, px,
};

use super::SettingsView;

pub(super) type FormBounds = Rc<RefCell<HashMap<ElementId, Bounds<Pixels>>>>;

impl SettingsView {
    pub(super) fn track_form_control(
        &self,
        element: AnyElement,
        focus: &FocusHandle,
    ) -> AnyElement {
        if self.caption_buttons {
            Control { element, focus: focus.into(), positions: self.form_bounds.clone() }.into_any()
        } else {
            element
        }
    }

    /// The visible part of a picker's button in Settings coordinates.
    pub fn picker_anchor(&self, id: &str) -> Option<Bounds<Pixels>> {
        let focus = self.focus.get(&format!("picker-{id}"))?;
        let bounds = self
            .form_bounds
            .borrow()
            .get(&ElementId::from(focus))?
            .intersect(&self.form_scroll.bounds());
        (!bounds.is_empty()).then_some(bounds)
    }

    pub(super) fn reveal_focused_control(&self, window: &Window, cx: &mut Context<Self>) {
        let Some(focus) = window.focused(cx) else { return };
        let positions = self.form_bounds.borrow();
        let Some(bounds) = positions.get(&ElementId::from(&focus)) else { return };
        let viewport = self.form_scroll.bounds();
        let spare = (viewport.size.height - bounds.size.height).max(px(0.0));
        let inset = px(Chrome::SPACE_SMALL).min(spare / 2.0);
        let top = viewport.top() + inset;
        let bottom = viewport.bottom() - inset;
        let mut offset = self.form_scroll.offset();
        let correction = if bounds.top() < top || bounds.size.height > viewport.size.height {
            top - bounds.top()
        } else if bounds.bottom() > bottom {
            bottom - bounds.bottom()
        } else {
            return;
        };
        offset.y = (offset.y + correction).clamp(-self.form_scroll.max_offset().y, px(0.0));
        self.form_scroll.set_offset(offset);
        cx.notify();
    }
}

/// Records the exact control bounds without adding a node to the form layout.
struct Control {
    element: AnyElement,
    focus: ElementId,
    positions: FormBounds,
}

impl Element for Control {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.element.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.positions.borrow_mut().insert(self.focus.clone(), bounds);
        self.element.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.element.paint(window, cx);
    }
}
