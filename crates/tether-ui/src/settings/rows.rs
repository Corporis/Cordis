//! One form row per [`Row`] variant, and the controls they hold.

use gpui::{AnyElement, Context, IntoElement, Role, Toggled, div, prelude::*, px};

use super::{
    BUTTON_HEIGHT, BUTTON_RADIUS, BUTTON_ROW_PAD, CONTROL, SECTION, SWITCH_HEIGHT, SWITCH_INSET,
    SWITCH_KNOB, SWITCH_KNOB_RGB, SWITCH_OFF_ALPHA, SWITCH_WIDTH, SettingsInk, SettingsView, line,
};
use crate::Chrome;
use crate::form::{Footer, Row, RowAction, SettingsEvent, Tone};
use crate::icons::{Icon, Style, named_symbol as named};
use crate::paint::{MONO_FONT, paint, tip};

pub(super) fn row(
    view: &mut SettingsView,
    row: &Row,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    match row {
        Row::Link { id, title, icon, mark, help } => {
            link(view, id, title, *icon, *mark, help.as_deref(), cx)
        }
        Row::Value { label, value } => value_row(view, label, value),
        Row::Press { id, label, value } => press(view, id, label, value, cx),
        Row::Actions { label, value, actions } => actions_row(view, label, value, actions, cx),
        Row::Detail { title, detail, actions } => detail_row(view, title, detail, actions, cx),
        Row::Button { id, title, destructive } => button(view, id, title, *destructive, cx),
        Row::Field { id, label, value, placeholder, secure } => {
            let field = view.field(id, value, placeholder, *secure, cx);
            line()
                .child(div().flex_none().child(label.clone()))
                .child(div().flex_1().min_w(px(0.0)).child(field))
                .into_any_element()
        }
        Row::Choice { id, options, selected } => choice(view, id, options, *selected, cx),
        Row::Picker { id, label, value } => picker(view, id, label, value, cx),
        Row::Toggle { id, label, symbol, on, help } => {
            toggle(view, id, label, symbol.as_deref(), *on, help.as_deref(), cx)
        }
        Row::Note { text, tone } => note(view, text, *tone),
    }
}

fn secondary(view: &SettingsView) -> gpui::Rgba {
    paint(view.ink.chrome.subtle, view.ink.chrome.subtle_alpha)
}

fn link(
    view: &SettingsView,
    id: &str,
    title: &str,
    icon: Option<Icon>,
    mark: Option<(Icon, Tone)>,
    help: Option<&str>,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let ink = view.ink;
    let key = id.to_owned();
    let mut link = line()
        .id(gpui::ElementId::Name(format!("link-{id}").into()))
        .role(Role::Button)
        .aria_label(title.to_owned())
        .children(icon.map(|which| view.symbol(which, ink.chrome.text, ink.chrome.text_alpha)))
        .child(div().flex_1().truncate().child(title.to_owned()))
        .children(mark.map(|(which, tone)| {
            let (rgb, alpha) = ink.chrome.tone(tone);
            view.symbol(which, rgb, alpha)
        }))
        .child(view.symbol(Icon::ChevronRight, ink.chrome.subtle, ink.chrome.subtle_alpha * 0.7))
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Link(key.clone()))));
    if let Some(help) = help {
        link = link.tooltip(tip(help.to_owned(), ink.chrome));
    }
    link.into_any_element()
}

fn value_row(view: &SettingsView, label: &str, value: &str) -> AnyElement {
    line()
        .child(div().flex_1().child(label.to_owned()))
        .child(div().text_color(secondary(view)).truncate().child(value.to_owned()))
        .into_any_element()
}

fn press(
    view: &SettingsView,
    id: &str,
    label: &str,
    value: &str,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let key = id.to_owned();
    line()
        .id(gpui::ElementId::Name(format!("press-{id}").into()))
        .role(Role::Button)
        .aria_label(label.to_owned())
        .aria_value(value.to_owned())
        .child(div().flex_none().child(label.to_owned()))
        .child(
            div()
                .flex_1()
                .flex()
                .justify_end()
                .min_w(px(0.0))
                .text_color(secondary(view))
                .truncate()
                .child(value.to_owned()),
        )
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Link(key.clone()))))
        .into_any_element()
}

fn actions_row(
    view: &SettingsView,
    label: &str,
    value: &str,
    actions: &[RowAction],
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    line()
        .child(div().flex_none().child(label.to_owned()))
        .child(
            div()
                .flex_1()
                .flex()
                .justify_end()
                .text_color(secondary(view))
                .truncate()
                .child(value.to_owned()),
        )
        .children(actions.iter().map(|action| action_button(view, action, cx)))
        .into_any_element()
}

/// A name over a monospaced caption, the actions beside both (`SecuritySettings`'
/// host keys).
fn detail_row(
    view: &SettingsView,
    title: &str,
    detail: &str,
    actions: &[RowAction],
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    line()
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
                        .text_color(secondary(view))
                        .child(detail.to_owned()),
                ),
        )
        .children(actions.iter().map(|action| action_button(view, action, cx)))
        .into_any_element()
}

/// One of a row's icon-only actions, named on hover.
fn action_button(
    view: &SettingsView,
    action: &RowAction,
    cx: &mut Context<SettingsView>,
) -> gpui::Stateful<gpui::Div> {
    let ink = view.ink;
    let key = action.id.clone();
    let alpha = if action.enabled { ink.chrome.text_alpha } else { ink.chrome.subtle_alpha * 0.5 };
    div()
        .id(gpui::ElementId::Name(format!("action-{}", action.id).into()))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(CONTROL))
        .child(view.symbol(action.icon, ink.chrome.text, alpha))
        .tooltip(tip(action.help.clone(), ink.chrome))
        .when(action.enabled, |button| {
            button.on_click(
                cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Action(key.clone()))),
            )
        })
}

fn button(
    view: &SettingsView,
    id: &str,
    title: &str,
    destructive: bool,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let ink = view.ink;
    let key = id.to_owned();
    line()
        .py(px(BUTTON_ROW_PAD))
        .child(
            div()
                .id(gpui::ElementId::Name(format!("button-{id}").into()))
                .role(Role::Button)
                .aria_label(title.to_owned())
                .flex_none()
                .h(px(BUTTON_HEIGHT))
                .px(px(Chrome::SPACE_INSET))
                .flex()
                .items_center()
                .rounded(px(BUTTON_RADIUS))
                .bg(paint(ink.control, ink.control_alpha))
                .when(destructive, |button| button.text_color(paint(ink.chrome.danger, 1.0)))
                .child(title.to_owned())
                .on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Button(key.clone()))),
                ),
        )
        .into_any_element()
}

fn choice(
    view: &SettingsView,
    id: &str,
    options: &[(Icon, String)],
    selected: usize,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let ink = view.ink;
    line()
        .gap(px(SECTION))
        .children(options.iter().enumerate().map(|(index, (which, title))| {
            let chosen = index == selected;
            let key = id.to_owned();
            let (color, alpha) = if chosen {
                (ink.chrome.text, ink.chrome.text_alpha)
            } else {
                (ink.chrome.subtle, ink.chrome.subtle_alpha)
            };
            let rule = if chosen {
                paint(ink.chrome.text, ink.chrome.text_alpha)
            } else {
                paint(ink.chrome.separator, 0.35)
            };
            div()
                .id(gpui::ElementId::Name(format!("choice-{id}-{index}").into()))
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(Chrome::SPACE_SMALL))
                .py(px(Chrome::SPACE_GROUP))
                .child(view.symbol(*which, color, alpha))
                .child(div().w_full().h(px(Chrome::HAIRLINE)).bg(rule))
                .tooltip(tip(title.clone(), ink.chrome))
                .on_click(
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(SettingsEvent::Chose(key.clone(), index))
                    }),
                )
        }))
        .into_any_element()
}

fn picker(
    view: &SettingsView,
    id: &str,
    label: &str,
    value: &str,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let ink = view.ink;
    let key = id.to_owned();
    line()
        .id(gpui::ElementId::Name(format!("picker-{id}").into()))
        .role(Role::Button)
        .aria_label(label.to_owned())
        .aria_value(value.to_owned())
        .child(div().flex_1().child(label.to_owned()))
        .child(div().child(value.to_owned()))
        .child(view.symbol(Icon::ChevronDown, ink.chrome.subtle, ink.chrome.subtle_alpha))
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Picker(key.clone()))))
        .into_any_element()
}

fn toggle(
    view: &SettingsView,
    id: &str,
    label: &str,
    symbol: Option<&str>,
    on: bool,
    help: Option<&str>,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let ink = view.ink;
    let key = id.to_owned();
    let flipped = !on;
    let mut row =
        line()
            .id(gpui::ElementId::Name(format!("toggle-{id}").into()))
            .role(Role::Switch)
            .aria_label(label.to_owned())
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .children(symbol.map(|name| {
                named(view.symbols.as_deref(), name, Style::Symbol, ink.chrome.text, 1.0)
            }))
            .child(div().flex_1().truncate().child(label.to_owned()))
            .child(switch(ink, on))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(SettingsEvent::Toggled(key.clone(), flipped))
            }));
    if let Some(help) = help {
        row = row.tooltip(tip(help.to_owned(), ink.chrome));
    }
    row.into_any_element()
}

fn note(view: &SettingsView, text: &str, tone: Tone) -> AnyElement {
    line()
        .py(px(Chrome::SPACE_GROUP))
        .text_color(view.tone(tone))
        .child(text.to_owned())
        .into_any_element()
}

/// A Mac switch: an accent capsule with its knob at the end it is set to.
fn switch(ink: SettingsInk, on: bool) -> impl IntoElement {
    let track =
        if on { paint(ink.chrome.accent, 1.0) } else { paint(ink.chrome.text, SWITCH_OFF_ALPHA) };
    div()
        .flex_none()
        .w(px(SWITCH_WIDTH))
        .h(px(SWITCH_HEIGHT))
        .rounded(px(SWITCH_HEIGHT / 2.0))
        .bg(track)
        .flex()
        .items_center()
        .px(px(SWITCH_INSET))
        .when(on, |track| track.justify_end())
        .child(
            div()
                .w(px(SWITCH_KNOB))
                .h(px(SWITCH_HEIGHT - 2.0 * SWITCH_INSET))
                .rounded(px(SWITCH_HEIGHT / 2.0))
                .bg(paint(SWITCH_KNOB_RGB, 1.0)),
        )
}

pub(super) fn footer_button(
    view: &SettingsView,
    button: &Footer,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let ink = view.ink;
    let key = button.id.clone();
    let enabled = button.enabled;
    div()
        .id(gpui::ElementId::Name(format!("footer-{}", button.id).into()))
        .flex_none()
        .h(px(BUTTON_HEIGHT))
        .px(px(Chrome::SPACE_INSET))
        .flex()
        .items_center()
        .rounded(px(BUTTON_RADIUS))
        .map(|chip| {
            if button.default && enabled {
                chip.bg(paint(ink.chrome.accent, 1.0)).text_color(paint(0xFFFFFF, 1.0))
            } else {
                chip.bg(paint(ink.control, ink.control_alpha))
            }
        })
        .when(!enabled, |chip| chip.opacity(0.5))
        .child(button.title.clone())
        .when(enabled, |chip| {
            chip.on_click(
                cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Button(key.clone()))),
            )
        })
        .into_any_element()
}
