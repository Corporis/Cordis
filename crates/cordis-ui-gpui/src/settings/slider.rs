//! A percentage slider with an unsaved drag preview and one change on release.

use std::cell::Cell;
use std::ops::RangeInclusive;
use std::rc::Rc;

use accesskit::ActionData;
use cordis_ui::{Chrome, SettingsEvent};
use gpui::{
    AccessibleAction, Bounds, Context, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Role, canvas, div, prelude::*, px, relative,
};

use super::{RING, SettingsPaint, SettingsView};
use crate::paint::paint;

const TRACK_WIDTH: f32 = 144.0;
const THUMB: f32 = 12.0;

pub(super) fn percentage(
    view: &mut SettingsView,
    id: &str,
    label: &str,
    value: u8,
    range: RangeInclusive<u8>,
    cx: &mut Context<SettingsView>,
) -> gpui::Div {
    let min = *range.start();
    let max = (*range.end()).max(min);
    let shown = match &view.slider_drag {
        Some((active, preview)) if active == id => *preview,
        _ => value.clamp(min, max),
    };
    let fraction = f32::from(shown.saturating_sub(min)) / f32::from(max.saturating_sub(min).max(1));
    let ink = view.ink(cx);
    let metrics = view.metrics();
    let (active, _) = ink.highlight();
    let track = paint(ink.chrome.text, if ink.chrome.contrast.is_some() { 1.0 } else { 0.18 });
    let key = format!("slider-{id}");
    let focus = view.focus_handle(&key, cx);
    let bounds = Rc::new(Cell::new(None));
    let probe = bounds.clone();
    let input = SliderInput { id: id.into(), range: min..=max, bounds };
    let down = input.clone();
    let moving = input.clone();
    let pointer = cx.entity().downgrade();
    let up = input.clone();
    let up_outside = input.clone();
    let keys = input.clone();
    let focus_on_press = focus.clone();
    let ring = ink.ring();
    let selector = key.clone();
    let rail = div()
        .relative()
        .w_full()
        .h(px(Chrome::RAIL))
        .rounded_full()
        .bg(track)
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .h_full()
                .w(relative(fraction))
                .rounded_full()
                .bg(paint(active, 1.0)),
        )
        .child(
            div()
                .absolute()
                .left(relative(fraction))
                .top(px((3.0 - THUMB) / 2.0))
                .ml(px(-THUMB / 2.0))
                .size(px(THUMB))
                .rounded_full()
                .bg(paint(active, 1.0)),
        )
        .child(
            canvas(
                move |bounds, _, _| probe.set(Some(bounds)),
                move |_, (), window, _| {
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase.bubble()
                            && pointer
                                .read_with(cx, |view, _| moving.dragging(view))
                                .unwrap_or(false)
                        {
                            let _ = pointer.update(cx, |view, cx| {
                                if event.pressed_button == Some(MouseButton::Left) {
                                    moving.preview(view, event.position.x, cx);
                                } else {
                                    view.cancel_percentage_preview(cx);
                                }
                            });
                        }
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
    let entity = cx.entity().downgrade();
    let set = input.clone();
    let mut slider = div()
        .id(gpui::ElementId::Name(key.clone().into()))
        .accessibility_id(key)
        .debug_selector(move || selector.clone())
        .role(Role::Slider)
        .aria_label(label.to_owned())
        .aria_value(format!("{shown}%"))
        .aria_numeric_value(f64::from(shown))
        .aria_min_numeric_value(f64::from(min))
        .aria_max_numeric_value(f64::from(max))
        .aria_numeric_value_step(1.0)
        .on_a11y_action(AccessibleAction::SetValue, move |data, _, cx| {
            if let Some(ActionData::NumericValue(next)) = data
                && next.is_finite()
            {
                let _ =
                    entity.update(cx, |view, cx| set.commit(view, next.round() as u8, value, cx));
            }
        })
        .track_focus(&focus)
        .border(px(RING))
        .border_color(gpui::transparent_black())
        .rounded(px(view.control_radius(cx)))
        .focus_visible(move |style| style.border_color(ring))
        .flex()
        .items_center()
        .w(px(TRACK_WIDTH))
        .min_w(px(0.0))
        .h(px(metrics.control))
        .px(px(THUMB / 2.0))
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                window.focus(&focus_on_press, cx);
                down.preview(view, event.position.x, cx);
                cx.stop_propagation();
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |view, event: &MouseUpEvent, _, cx| {
                up.release(view, event.position.x, value, cx);
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(move |view, event: &MouseUpEvent, _, cx| {
                up_outside.release(view, event.position.x, value, cx);
            }),
        )
        .on_key_down(cx.listener(move |view, event: &KeyDownEvent, _, cx| {
            if event.keystroke.modifiers.modified() {
                return;
            }
            let next = match event.keystroke.key.as_str() {
                "left" | "down" => shown.saturating_sub(1),
                "right" | "up" => shown.saturating_add(1),
                "pagedown" => shown.saturating_sub(5),
                "pageup" => shown.saturating_add(5),
                "home" => min,
                "end" => max,
                "escape" if keys.dragging(view) => {
                    view.cancel_percentage_preview(cx);
                    cx.stop_propagation();
                    return;
                }
                _ => return,
            };
            keys.commit(view, next, value, cx);
            cx.stop_propagation();
        }))
        .child(rail);
    for (action, next) in [
        (AccessibleAction::Increment, shown.saturating_add(1)),
        (AccessibleAction::Decrement, shown.saturating_sub(1)),
    ] {
        let entity = cx.entity().downgrade();
        let input = input.clone();
        slider = slider.on_a11y_action(action, move |_, _, cx| {
            let _ = entity.update(cx, |view, cx| input.commit(view, next, value, cx));
        });
    }

    let slider = view.form_control(slider, &focus);
    div().flex().items_center().gap(px(Chrome::SPACE_GROUP)).min_w(px(0.0)).child(slider).child(
        div()
            .flex_none()
            .w(px(Chrome::SLIDER_VALUE_WIDTH))
            .text_right()
            .text_color(view.secondary(cx))
            .child(format!("{shown}%")),
    )
}

#[derive(Clone)]
struct SliderInput {
    id: String,
    range: RangeInclusive<u8>,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl SliderInput {
    fn dragging(&self, view: &SettingsView) -> bool {
        view.slider_drag.as_ref().is_some_and(|(id, _)| id == &self.id)
    }

    fn at(&self, x: Pixels) -> Option<u8> {
        let bounds = self.bounds.get()?;
        let fraction = f32::from(x - bounds.left()) / f32::from(bounds.size.width).max(1.0);
        let span = self.range.end().saturating_sub(*self.range.start());
        Some(*self.range.start() + (fraction.clamp(0.0, 1.0) * f32::from(span)).round() as u8)
    }

    fn preview(&self, view: &mut SettingsView, x: Pixels, cx: &mut Context<SettingsView>) {
        let Some(next) = self.at(x) else { return };
        if view.slider_drag.as_ref().is_some_and(|(id, value)| id == &self.id && *value == next) {
            return;
        }
        view.slider_drag = Some((self.id.clone(), next));
        cx.emit(SettingsEvent::PreviewPercentage(self.id.clone(), Some(next)));
        cx.notify();
    }

    fn release(
        &self,
        view: &mut SettingsView,
        x: Pixels,
        saved: u8,
        cx: &mut Context<SettingsView>,
    ) {
        if self.dragging(view) {
            self.commit(view, self.at(x).unwrap_or(saved), saved, cx);
            cx.stop_propagation();
        }
    }

    fn commit(
        &self,
        view: &mut SettingsView,
        value: u8,
        saved: u8,
        cx: &mut Context<SettingsView>,
    ) {
        let value = value.clamp(*self.range.start(), *self.range.end());
        if value != saved {
            if self.dragging(view) {
                view.slider_drag = None;
                cx.notify();
            }
            cx.emit(SettingsEvent::SetPercentage(self.id.clone(), value));
        } else if self.dragging(view) {
            view.cancel_percentage_preview(cx);
        }
    }
}
