//! The tab strip: chips, their faces and close boxes, and the add button.

use gpui::{
    ClickEvent, Context, FontWeight, IntoElement, MouseButton, Role, SharedString, Stateful, div,
    prelude::*, px, rgb,
};

use super::drag::{chip_source, draggable_chip};
use super::{ChromeEvent, ChromeView};
use crate::icons::{Icon, Style, icon, named_symbol};
use crate::paint::{HOVER_OPACITY, TITLE_LINE, hit, paint, rule};
use crate::{Chrome, Tab};

pub(super) fn tab_row(view: &ChromeView, cx: &mut Context<ChromeView>) -> Stateful<gpui::Div> {
    let chips = chips(view, true, Chrome::TAB, cx);
    div()
        .id("horizontal-tabs")
        .debug_selector(|| "horizontal-tabs".to_owned())
        .flex()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .h(px(Chrome::TAB))
        .gap(px(Chrome::SPACE_SMALL))
        .overflow_x_scroll()
        .track_scroll(&view.tab_scroll.handle)
        .children(chips)
}

pub(super) fn chips(
    view: &ChromeView,
    horizontal: bool,
    span: f32,
    cx: &mut Context<ChromeView>,
) -> Vec<gpui::Div> {
    let count = view.tabs.len();
    let mut chips = Vec::with_capacity(count);
    for index in 0..count {
        let tab = view.tabs[index].clone();
        chips.push(chip(view, &tab, index, horizontal, span, cx));
    }
    chips
}

fn chip(
    view: &ChromeView,
    tab: &Tab,
    index: usize,
    horizontal: bool,
    span: f32,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let row = if horizontal { Chrome::TAB } else { Chrome::TAB_SIDEBAR_ROW };
    let mut chip = div()
        .group(chip_group(index))
        .relative()
        .flex()
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(row))
        .gap(px(Chrome::SPACE_INLINE))
        .rounded(px(Chrome::ROW_RADIUS))
        .child(tab_face(view, tab, index, horizontal, cx))
        .child(close_slot(view, index, row, tab.selected, cx));
    chip = if horizontal {
        chip.pl(px(Chrome::SPACE_INSET)).pr(px(Chrome::SPACE_INSET))
    } else {
        chip.w(px(span)).pl(px(Chrome::SPACE_GROUP)).pr(px(Chrome::SPACE_SMALL))
    };
    let chip = chip.when(tab.selected, |chip| {
        chip.bg(rgb(view.ink.accent).opacity(Chrome::SELECTION_OPACITY))
            .child(rule(horizontal, view.ink))
    });
    draggable_chip(chip, index, horizontal, view, cx)
}

fn tab_face(
    view: &ChromeView,
    tab: &Tab,
    index: usize,
    horizontal: bool,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let color = if tab.selected { view.ink.text } else { view.ink.subtle };
    let alpha = if tab.selected { view.ink.text_alpha } else { view.ink.subtle_alpha };
    let row = if horizontal { Chrome::TAB } else { Chrome::TAB_SIDEBAR_ROW };
    let face = div()
        .id(("tab", index))
        .role(Role::Tab)
        .aria_label(
            tab.indicator
                .as_ref()
                .map_or_else(|| tab.title.clone(), |(_, label)| format!("{}, {label}", tab.title)),
        )
        .aria_selected(tab.selected)
        .debug_selector(move || format!("tab-{index}"))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.send(ChromeEvent::Select(index), cx);
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.send(ChromeEvent::Menu(index), cx);
            }),
        )
        // A middle click closes the tab, as on the Mac.
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if index < this.tabs.len() {
                    this.send(ChromeEvent::Close(index), cx);
                }
            }),
        )
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_INLINE))
        .h(px(row))
        .child(if let Some((color, _)) = &tab.indicator {
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(11.0))
                .child(div().size(px(8.0)).rounded_full().bg(rgb(*color)))
                .into_any_element()
        } else if tab.symbol.is_empty() {
            icon(view.symbols.as_deref(), Icon::Terminal, Style::Symbol, color, alpha)
                .into_any_element()
        } else {
            named_symbol(view.symbols.as_deref(), &tab.symbol, Style::Symbol, color, alpha)
                .into_any_element()
        });
    let editing = view.renaming.as_ref().filter(|rename| rename.index == index);
    let title = match editing {
        // The field is the title, in the title's face (`UIStyle.title`, medium in the strip).
        Some(rename) => div()
            .flex_none()
            .text_size(px(Chrome::TITLE))
            .line_height(px(TITLE_LINE))
            .text_color(paint(color, alpha))
            .when(horizontal, |field| field.font_weight(FontWeight::MEDIUM))
            .child(rename.field.clone()),
        None => title_text(&tab.title, color, alpha, horizontal),
    };
    // A chip being renamed keeps the pointer for its field.
    let face = if editing.is_some() { face } else { chip_source(face, index, view.ink.accent) };
    if horizontal { face.child(title) } else { face.flex_1().min_w(px(0.0)).child(title) }
}

fn title_text(title: &str, color: u32, alpha: f32, medium: bool) -> gpui::Div {
    let mut text = div()
        .min_w(px(0.0))
        .max_w(px(Chrome::TAB_TITLE_WIDTH))
        .truncate()
        .text_size(px(Chrome::TITLE))
        .line_height(px(TITLE_LINE))
        .text_color(paint(color, alpha))
        .child(title.to_owned());
    if medium {
        text = text.font_weight(FontWeight::MEDIUM);
    }
    text
}

/// The close box shows on the selected tab and on the one under the pointer,
/// the Mac rule. Hidden, it still holds its width so titles do not move.
fn close_slot(
    view: &ChromeView,
    index: usize,
    row: f32,
    selected: bool,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.ink;
    let slot = div()
        .id(("close", index))
        .role(Role::Button)
        .aria_label(format!("Close {}", view.tabs[index].title))
        .debug_selector(move || format!("close-{index}"))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            if index < this.tabs.len() {
                this.send(ChromeEvent::Close(index), cx);
            }
        }))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(Chrome::ICON))
        .h(px(row))
        .rounded(px(Chrome::ROW_RADIUS))
        .hover(|style| style.bg(rgb(ink.text).opacity(HOVER_OPACITY)))
        .child(icon(
            view.symbols.as_deref(),
            Icon::Close,
            Style::TabClose,
            ink.subtle,
            ink.subtle_alpha,
        ));
    if selected {
        slot
    } else {
        slot.opacity(0.0).group_hover(chip_group(index), |style| style.opacity(1.0))
    }
}

fn chip_group(index: usize) -> SharedString {
    format!("chip-{index}").into()
}

pub(super) fn plus(
    view: &ChromeView,
    row: f32,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let mut button = hit(
        "new-tab",
        "new-tab",
        false,
        view.ink,
        cx.listener(|this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.send(ChromeEvent::NewTab, cx);
        }),
    )
    .aria_label("New Tab")
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .w(px(Chrome::TAB))
    .h(px(row));
    let ink = view.ink;
    button = button.child(icon(
        view.symbols.as_deref(),
        Icon::Plus,
        Style::Symbol,
        ink.subtle,
        ink.subtle_alpha,
    ));
    button
}
