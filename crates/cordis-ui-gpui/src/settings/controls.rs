//! The controls a form row holds: push and pop-up buttons, a text field's
//! frame, a segmented control, a switch, a shortcut's well, and the icon
//! buttons of a list. One height, one corner, one focus ring.

use gpui::{
    AnyElement, Context, Entity, FocusHandle, KeyDownEvent, Role, Stateful, Toggled, div,
    prelude::*, px,
};

use super::{Metrics, RING, SWITCH_INSET, SWITCH_OFF_ALPHA, SettingsInk, SettingsView, WELL_WIDTH};
use crate::field::TextField;
use crate::icons::Icon;
use crate::paint::{paint, tip};
use cordis_ui::Chrome;
use cordis_ui::{Footer, RowAction, SettingsEvent, Slot};

/// `element` as a stop for Tab: it holds `focus`, draws the ring while the
/// keyboard put it there, and sends `event` on Space or Return.
pub(super) fn focusable(
    element: Stateful<gpui::Div>,
    focus: &FocusHandle,
    event: SettingsEvent,
    ink: SettingsInk,
    cx: &mut Context<SettingsView>,
) -> Stateful<gpui::Div> {
    let ring = ink.ring();
    let border = ink
        .chrome
        .contrast
        .map_or(gpui::transparent_black(), |_| paint(ink.chrome.text, 1.0).into());
    element
        .track_focus(focus)
        .border(px(RING))
        .border_color(border)
        .focus_visible(move |style| style.border_color(ring))
        .on_key_down(cx.listener(move |_, key: &KeyDownEvent, _, cx| {
            let modified = key.keystroke.modifiers.modified();
            if matches!(key.keystroke.key.as_str(), "space" | "enter") && !modified {
                cx.emit(event.clone());
                cx.stop_propagation();
            }
        }))
}

pub(super) fn form_focusable(
    element: Stateful<gpui::Div>,
    focus: &FocusHandle,
    event: SettingsEvent,
    view: &SettingsView,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    view.form_control(focusable(element, focus, event, view.ink, cx), focus)
}

/// A push button: a word on the control fill, red when it destroys.
pub(super) fn push_button(
    view: &mut SettingsView,
    id: &str,
    title: &str,
    destructive: bool,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let ink = view.ink;
    let key = format!("button-{id}");
    let focus = view.focus_handle(&key, cx);
    let event = SettingsEvent::Button(id.to_owned());
    let click = event.clone();
    form_focusable(
        chip(ink, view.metrics(), &key)
            .debug_selector(|| key.clone())
            .role(Role::Button)
            .aria_label(title.to_owned())
            .when(destructive, |button| button.text_color(paint(ink.chrome.danger, 1.0)))
            .child(title.to_owned())
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(click.clone()))),
        &focus,
        event,
        view,
        cx,
    )
}

/// Cancel and Save under a page: the default one in the accent.
pub(super) fn footer_button(
    view: &mut SettingsView,
    button: &Footer,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let ink = view.ink;
    let key = format!("footer-{}", button.id);
    let enabled = button.enabled;
    let event = SettingsEvent::Button(button.id.clone());
    let click = event.clone();
    let focus = view.focus_handle(&key, cx);
    let (highlight, highlighted_text) = ink.highlight();
    let chip = chip(ink, view.metrics(), &key)
        .role(Role::Button)
        .aria_label(button.title.clone())
        .min_w(px(72.0))
        .justify_center()
        .when(button.default && enabled, |chip| {
            chip.bg(paint(highlight, 1.0)).text_color(paint(highlighted_text, 1.0))
        })
        .when(!enabled, |chip| {
            if let Some(colors) = ink.chrome.contrast {
                chip.border(px(RING))
                    .border_color(paint(colors.disabled, 1.0))
                    .text_color(paint(colors.disabled, 1.0))
            } else {
                chip.opacity(0.45)
            }
        })
        .child(button.title.clone());
    if !enabled {
        return chip.into_any_element();
    }
    focusable(
        chip.on_click(cx.listener(move |_, _, _, cx| cx.emit(click.clone()))),
        &focus,
        event,
        ink,
        cx,
    )
    .into_any_element()
}

/// A pop-up button: what is chosen, and the mark that says a menu opens.
pub(super) fn pop_up(
    view: &mut SettingsView,
    key: &str,
    value: &str,
    event: SettingsEvent,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let m = view.metrics();
    let ink = view.ink;
    let focus = view.focus_handle(key, cx);
    let click = event.clone();
    form_focusable(
        chip(ink, view.metrics(), key)
            .debug_selector(|| key.to_owned())
            .role(Role::Button)
            .aria_value(value.to_owned())
            .gap(px(Chrome::SPACE_INLINE))
            .max_w(px(m.field_width))
            .pr(px(Chrome::SPACE_INLINE))
            .child(div().min_w(px(0.0)).truncate().child(value.to_owned()))
            .child(view.symbol(Icon::ChevronUpDown, ink.chrome.text, ink.chrome.text_alpha * 0.8))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(click.clone()))),
        &focus,
        event,
        view,
        cx,
    )
}

/// A stepper: the value, and a step down and a step up beside it, each a
/// stop for Tab that Space or Return presses.
pub(super) fn stepper(
    view: &mut SettingsView,
    id: &str,
    label: &str,
    value: &str,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let m = view.metrics();
    let ink = view.ink;
    let steps: Vec<AnyElement> = [(false, Icon::Minus, "Decrease"), (true, Icon::Plus, "Increase")]
        .into_iter()
        .map(|(up, which, name)| {
            let key = format!("step-{id}-{}", if up { "up" } else { "down" });
            let focus = view.focus_handle(&key, cx);
            let event = SettingsEvent::Step(id.to_owned(), up);
            let click = event.clone();
            form_focusable(
                div()
                    .id(gpui::ElementId::Name(key.clone().into()))
                    .debug_selector(|| key.clone())
                    .role(Role::Button)
                    .aria_label(format!("{name} {label}"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(m.control + RING))
                    .rounded(px(m.control_radius))
                    .child(view.symbol(which, ink.chrome.text, ink.chrome.text_alpha))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(click.clone()))),
                &focus,
                event,
                view,
                cx,
            )
        })
        .collect();
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_GROUP))
        .child(div().min_w(px(44.0)).flex().justify_end().child(value.to_owned()))
        .child(
            div()
                .flex()
                .flex_row()
                .rounded(px(m.control_radius))
                .bg(paint(ink.control, ink.control_alpha))
                .children(steps),
        )
        .into_any_element()
}

/// A text field's frame: the window's fill inside a hairline, and the
/// accent's ring while the caret is in it.
pub(super) fn field_frame(
    view: &SettingsView,
    id: &str,
    field: Entity<TextField>,
    full: bool,
    cx: &gpui::App,
) -> AnyElement {
    let m = view.metrics();
    let ink = view.ink;
    // A phone's form field is the row's trailing text, as in Settings:
    // no box of its own inside the card's.
    if view.phone.is_some() && !full {
        return div()
            .flex_1()
            .min_w(px(80.0))
            .h(px(m.row))
            .flex()
            .items_center()
            .child(field)
            .into_any_element();
    }
    let focused = view.focused_field.as_deref() == Some(id);
    let border = if focused {
        ink.ring()
    } else {
        paint(ink.chrome.separator, ink.chrome.separator_alpha * 1.6)
    };
    let frame = div()
        .flex_none()
        .when(full, |frame| frame.flex_1())
        .when(!full, |frame| frame.flex_shrink(1.0).w(px(m.field_width)))
        .min_w(px(80.0))
        .h(px(m.control + RING))
        .flex()
        .items_center()
        .px(px(Chrome::SPACE_INLINE))
        .rounded(px(m.control_radius))
        .bg(paint(ink.window, 1.0))
        .border(px(if focused { RING } else { Chrome::HAIRLINE }))
        .border_color(border)
        .child(field.clone());
    view.form_control(frame, field.read(cx).focus_handle())
}

/// A segmented control: each choice named, the chosen one raised. `fill`
/// spreads it across the row, its segments sharing the width.
pub(super) fn segmented(
    view: &mut SettingsView,
    id: &str,
    options: &[(Icon, String)],
    selected: usize,
    fill: bool,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let m = view.metrics();
    let ink = view.ink;
    let raised = ink
        .chrome
        .contrast
        .map_or(paint(ink.chrome.text, 0.16), |colors| paint(colors.selection, 1.0));
    let segments: Vec<AnyElement> = options
        .iter()
        .enumerate()
        .map(|(index, (which, title))| {
            let key = format!("choice-{id}-{index}");
            let focus = view.focus_handle(&key, cx);
            let event = SettingsEvent::Chose(id.to_owned(), index);
            let click = event.clone();
            let chosen = index == selected;
            let text = ink
                .chrome
                .contrast
                .filter(|_| chosen)
                .map_or(ink.chrome.text, |colors| colors.selected_text);
            form_focusable(
                div()
                    .id(gpui::ElementId::Name(key.clone().into()))
                    .debug_selector(|| key.clone())
                    .role(Role::RadioButton)
                    .aria_label(title.clone())
                    .aria_toggled(if chosen { Toggled::True } else { Toggled::False })
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(Chrome::SPACE_SMALL))
                    .when(fill, |segment| segment.flex_1().min_w(px(0.0)))
                    .when(!fill, |segment| segment.min_w(px(88.0)))
                    .h(px(m.control - 2.0))
                    .px(px(Chrome::SPACE_GROUP))
                    .rounded(px(m.control_radius - 1.0))
                    .when(chosen, |segment| segment.bg(raised))
                    .text_color(paint(text, ink.chrome.text_alpha))
                    .child(view.symbol(*which, text, ink.chrome.text_alpha))
                    .child(title.clone())
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(click.clone()))),
                &focus,
                event,
                view,
                cx,
            )
        })
        .collect();
    div()
        .id(gpui::ElementId::Name(format!("choice-{id}").into()))
        .role(Role::RadioGroup)
        .when(fill, |control| control.flex_1())
        .when(!fill, |control| control.flex_none())
        .flex()
        .flex_row()
        .p(px(1.0))
        .rounded(px(m.control_radius))
        .bg(paint(ink.control, ink.control_alpha))
        .children(segments)
        .into_any_element()
}

/// A Mac switch: an accent capsule with its knob at the end it is set to.
pub(super) fn switch(ink: SettingsInk, m: Metrics, on: bool) -> gpui::Div {
    let contrast = ink.chrome.contrast.is_some();
    let (highlight, highlighted_text) = ink.highlight();
    let track = if on {
        paint(highlight, 1.0)
    } else if contrast {
        paint(ink.window, 1.0)
    } else {
        paint(ink.chrome.text, SWITCH_OFF_ALPHA)
    };
    let knob_color = if contrast && !on { ink.chrome.text } else { highlighted_text };
    let knob = m.switch_height - 2.0 * SWITCH_INSET;
    div()
        .flex_none()
        .w(px(m.switch_width))
        .h(px(m.switch_height))
        .rounded(px(m.switch_height / 2.0))
        .bg(track)
        .when(contrast, |track| track.border_1().border_color(paint(ink.chrome.text, 1.0)))
        .flex()
        .items_center()
        .px(px(SWITCH_INSET))
        .when(on, |track| track.justify_end())
        .child(
            div()
                .size(px(knob))
                .rounded(px(knob / 2.0))
                .bg(paint(knob_color, 1.0))
                .border(px(0.5))
                .border_color(paint(0x000000, 0.12)),
        )
}

/// One of a command's shortcuts: the chord as the Mac writes it, or an
/// empty well; the accent while it listens, the warning tint when the
/// chord is another command's too.
pub(super) fn well(
    view: &mut SettingsView,
    slot: &Slot,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let m = view.metrics();
    let ink = view.ink;
    let key = format!("well-{}", slot.id);
    let focus = view.focus_handle(&key, cx);
    let event = SettingsEvent::Action(slot.id.clone());
    let click = event.clone();
    let (shown, color) = if slot.listening {
        ("Type Shortcut".to_owned(), view.secondary())
    } else if slot.conflict {
        (slot.chord.clone(), paint(ink.chrome.warning, 1.0))
    } else {
        (slot.chord.clone(), paint(ink.chrome.text, ink.chrome.text_alpha))
    };
    let edge = if slot.listening {
        paint(ink.chrome.accent, 1.0)
    } else {
        paint(ink.chrome.separator, ink.chrome.separator_alpha * 1.6)
    };
    let label = if slot.chord.is_empty() { "No shortcut" } else { slot.chord.as_str() };
    let well = focusable(
        div()
            .id(gpui::ElementId::Name(key.clone().into()))
            .debug_selector(|| key.clone())
            .role(Role::Button)
            .aria_label(label.to_owned())
            .flex_none()
            .w(px(WELL_WIDTH))
            .h(px(m.control + RING))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(m.control_radius))
            .bg(paint(ink.window, 1.0))
            .text_color(color)
            .child(div().truncate().child(shown))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(click.clone()))),
        &focus,
        event,
        ink,
        cx,
    )
    // The well's own edge, under the focus ring's colour.
    .border_color(edge);
    let well = if slot.conflict {
        well.tooltip(tip("Another command has this shortcut", ink.chrome))
    } else {
        well
    };
    view.form_control(well, &focus)
}

/// One of a list row's icon-only actions, named on hover and to VoiceOver.
pub(super) fn icon_button(
    view: &mut SettingsView,
    action: &RowAction,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let m = view.metrics();
    let ink = view.ink;
    let alpha = if action.enabled { ink.chrome.text_alpha } else { ink.chrome.subtle_alpha * 0.5 };
    let key = format!("action-{}", action.id);
    let button = div()
        .id(gpui::ElementId::Name(key.clone().into()))
        .debug_selector(|| key.clone())
        .role(Role::Button)
        .aria_label(action.help.clone())
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(m.control + RING))
        .rounded(px(m.control_radius))
        .child(view.symbol(action.icon, ink.chrome.text, alpha))
        .tooltip(tip(action.help.clone(), ink.chrome));
    if !action.enabled {
        return button.into_any_element();
    }
    let focus = view.focus_handle(&key, cx);
    let event = SettingsEvent::Action(action.id.clone());
    let click = event.clone();
    form_focusable(
        button.on_click(cx.listener(move |_, _, _, cx| cx.emit(click.clone()))),
        &focus,
        event,
        view,
        cx,
    )
}

/// The fill and shape every button-like control shares.
fn chip(ink: SettingsInk, m: Metrics, key: &str) -> Stateful<gpui::Div> {
    div()
        .id(gpui::ElementId::Name(key.to_owned().into()))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .h(px(m.control + RING))
        .px(px(Chrome::SPACE_INSET - RING))
        .rounded(px(m.control_radius))
        .bg(paint(ink.control, ink.control_alpha))
}
