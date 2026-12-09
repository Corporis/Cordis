//! One card row per [`Row`] kind: a name at the leading edge, and what it
//! is or what changes it at the trailing edge.

use gpui::{AnyElement, Context, IntoElement, Role, Toggled, div, prelude::*, px};

use super::controls::{
    field_frame, form_focusable, icon_button, pop_up, push_button, segmented, stepper, switch, well,
};
use super::{RING, SettingsView, line};
use crate::icons::{Icon, Style, named_symbol as named};
use crate::paint::{MONO_FONT, tip};
use cordis_ui::Chrome;
use cordis_ui::{Row, RowAction, SettingsEvent, Slot, Tone};

pub(super) fn row(
    view: &mut SettingsView,
    row: &Row,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    match row {
        Row::Link { id, title, icon, mark, help } => {
            link(view, id, title, *icon, *mark, help.as_deref(), cx)
        }
        Row::Value { label, value } => labelled(view, label)
            .child(
                div().min_w(px(0.0)).text_color(view.secondary(cx)).truncate().child(value.clone()),
            )
            .into_any_element(),
        Row::Press { id, label, value } => {
            let control = pop_up(view, &format!("press-{id}"), value, link_event(id), cx);
            labelled(view, label).child(control).into_any_element()
        }
        Row::Actions { label, value, actions } => actions_row(view, label, value, actions, cx),
        Row::Command { label, value, id, title, destructive } => {
            let button = push_button(view, id, title, *destructive, cx);
            labelled(view, label)
                .child(
                    div()
                        .min_w(px(0.0))
                        .text_color(view.secondary(cx))
                        .truncate()
                        .child(value.clone()),
                )
                .child(button)
                .into_any_element()
        }
        Row::Detail { title, detail, actions } => detail_row(view, title, detail, actions, cx),
        Row::Button { id, title, destructive } => {
            // A button among other rows: at the row's trailing edge.
            let button = push_button(view, id, title, *destructive, cx);
            line(view.metrics()).justify_end().child(button).into_any_element()
        }
        Row::Field { id, label, value, placeholder, secure } => {
            let leading = view.phone.is_none();
            let field = view.field(id, value, placeholder, *secure, leading, cx);
            let frame = field_frame(view, id, field, false, cx);
            labelled(view, label).child(frame).into_any_element()
        }
        Row::Search { id, value, placeholder } => {
            let field = view.field(id, value, placeholder, false, true, cx);
            line(view.metrics())
                .py(px(Chrome::SPACE_INLINE))
                .child(field_frame(view, id, field, true, cx))
                .into_any_element()
        }
        // On a phone the choice is the row, across it: its segments say
        // what they choose.
        Row::Choice { id, options, selected, .. } if view.phone.is_some() => {
            let control = segmented(view, id, options, *selected, true, cx);
            line(view.metrics()).child(control).into_any_element()
        }
        Row::Choice { id, label, options, selected } => {
            let control = segmented(view, id, options, *selected, false, cx);
            labelled(view, label).child(control).into_any_element()
        }
        Row::Picker { id, label, value } => {
            let control =
                pop_up(view, &format!("picker-{id}"), value, SettingsEvent::Picker(id.clone()), cx);
            labelled(view, label).child(control).into_any_element()
        }
        Row::Stepper { id, label, value } => {
            let control = stepper(view, id, label, value, cx);
            labelled(view, label).child(control).into_any_element()
        }
        Row::Percentage { id, label, value, min, max } => {
            let control = super::slider::percentage(view, id, label, *value, *min..=*max, cx);
            labelled(view, label).child(control).into_any_element()
        }
        Row::Toggle { id, label, symbol, on, help } => {
            toggle(view, id, label, symbol.as_deref(), *on, help.as_deref(), cx)
        }
        Row::Shortcut { title, slots, reset } => shortcut(view, title, slots, reset.as_deref(), cx),
        // Notes are drawn under the card; one that reaches here stands alone.
        Row::Note { text, tone } => line(view.metrics())
            .text_color(view.tone(*tone, cx))
            .child(text.clone())
            .into_any_element(),
    }
}

fn link_event(id: &str) -> SettingsEvent {
    SettingsEvent::Link(id.to_owned())
}

/// A row with its name at the leading edge, taking the room the control
/// after it leaves.
fn labelled(view: &SettingsView, label: &str) -> gpui::Div {
    line(view.metrics()).child(div().flex_1().min_w(px(0.0)).truncate().child(label.to_owned()))
}

fn link(
    view: &mut SettingsView,
    id: &str,
    title: &str,
    icon: Option<Icon>,
    mark: Option<(Icon, Tone)>,
    help: Option<&str>,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let ink = view.ink(cx);
    let key = format!("link-{id}");
    let focus = view.focus_handle(&key, cx);
    let event = link_event(id);
    let click = event.clone();
    let mut link = line(view.metrics())
        .id(gpui::ElementId::Name(key.clone().into()))
        .debug_selector(|| key.clone())
        .role(Role::Link)
        .aria_label(title.to_owned())
        .children(icon.map(|which| view.symbol(which, ink.chrome.text, ink.chrome.text_alpha)))
        .child(div().flex_1().min_w(px(0.0)).truncate().child(title.to_owned()))
        .children(mark.map(|(which, tone)| {
            let (rgb, alpha) = ink.chrome.tone(tone);
            view.symbol(which, rgb, alpha)
        }))
        .child(view.symbol(
            Icon::ChevronRight,
            ink.chrome.subtle,
            ink.chrome.subtle_alpha * Chrome::MARK_OPACITY,
        ))
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(click.clone())));
    if let Some(help) = help {
        link = link.tooltip(tip(help.to_owned(), ink.chrome));
    }
    form_focusable(link, &focus, event, view, cx)
}

fn actions_row(
    view: &mut SettingsView,
    label: &str,
    value: &str,
    actions: &[RowAction],
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let buttons: Vec<AnyElement> =
        actions.iter().map(|action| icon_button(view, action, cx)).collect();
    labelled(view, label)
        .child(
            div().min_w(px(0.0)).text_color(view.secondary(cx)).truncate().child(value.to_owned()),
        )
        .child(div().flex_none().flex().flex_row().children(buttons))
        .into_any_element()
}

/// A name over a monospaced caption, the actions beside both (`SecuritySettings`'
/// host keys).
fn detail_row(
    view: &mut SettingsView,
    title: &str,
    detail: &str,
    actions: &[RowAction],
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let buttons: Vec<AnyElement> =
        actions.iter().map(|action| icon_button(view, action, cx)).collect();
    line(view.metrics())
        .py(px(Chrome::SPACE_INLINE))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(Chrome::SPACE_TIGHT))
                .child(div().truncate().child(title.to_owned()))
                .child(
                    div()
                        .font_family(MONO_FONT)
                        .text_size(px(Chrome::DETAIL))
                        .text_color(view.secondary(cx))
                        .child(detail.to_owned()),
                ),
        )
        .child(div().flex_none().flex().flex_row().children(buttons))
        .into_any_element()
}

fn toggle(
    view: &mut SettingsView,
    id: &str,
    label: &str,
    symbol: Option<&str>,
    on: bool,
    help: Option<&str>,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let m = view.metrics();
    let ink = view.ink(cx);
    let key = format!("toggle-{id}");
    let focus = view.focus_handle(&key, cx);
    let event = SettingsEvent::Toggled(id.to_owned(), !on);
    let click = event.clone();
    // The whole row flips the switch; the switch is where the keyboard is.
    let control = form_focusable(
        div()
            .id(gpui::ElementId::Name(format!("{key}-switch").into()))
            .flex_none()
            .rounded(px(m.control))
            .child(switch(ink, view.metrics(), on)),
        &focus,
        event,
        view,
        cx,
    );
    let mut row =
        line(view.metrics())
            .id(gpui::ElementId::Name(key.clone().into()))
            .debug_selector(|| key.clone())
            .role(Role::Switch)
            .aria_label(label.to_owned())
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .children(symbol.map(|name| {
                named(view.symbols.as_deref(), name, Style::Symbol, ink.chrome.text, 1.0)
            }))
            .child(div().flex_1().min_w(px(0.0)).truncate().child(label.to_owned()))
            .child(control)
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(click.clone())));
    if let Some(help) = help {
        row = row.tooltip(tip(help.to_owned(), ink.chrome));
    }
    row.into_any_element()
}

/// A command and its two shortcut wells, and its reset when it has one —
/// a place kept for it when not, so the wells line up down the list.
fn shortcut(
    view: &mut SettingsView,
    title: &str,
    slots: &[Slot; 2],
    reset: Option<&str>,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let m = view.metrics();
    let wells: Vec<AnyElement> = slots.iter().map(|slot| well(view, slot, cx)).collect();
    let reset = match reset {
        Some(id) => {
            let action = RowAction {
                id: id.to_owned(),
                icon: Icon::Reconnect,
                help: format!("Reset {title} to Default"),
                enabled: true,
            };
            icon_button(view, &action, cx)
        }
        None => div().flex_none().size(px(m.control + RING)).into_any_element(),
    };
    line(view.metrics())
        .child(div().flex_1().min_w(px(0.0)).truncate().child(title.to_owned()))
        .children(wells)
        .child(reset)
        .into_any_element()
}
