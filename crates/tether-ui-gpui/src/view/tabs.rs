//! The tab strip: chips, their faces and close boxes, and the add button.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, IntoElement, MouseButton, Role, SharedString,
    Stateful, div, prelude::*, px, rgb,
};

use super::drag::{chip_source, draggable_chip};
use super::tab_shape::{Opening, selected_tab};
use super::{ChromeEvent, ChromeView};
use crate::icons::{Icon, Style, icon, named_symbol};
use crate::paint::{HOVER_OPACITY, TITLE_LINE, hit, paint, rule};
use tether_ui::{Chrome, Meter, MeterTone, Tab};

/// The horizontal strip. The chips stand on its bottom line, a fillet in
/// from either end so the selected one's curves are not clipped. The strip
/// scrolls inside a wrapper that does not, which says where the strip is.
pub(super) fn tab_row(
    view: &ChromeView,
    opening: &Opening,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let chips = chips(view, true, Chrome::TAB, Some(opening), cx);
    let strip = div()
        .id("horizontal-tabs")
        .debug_selector(|| "horizontal-tabs".to_owned())
        .flex()
        .min_w(px(0.0))
        .flex_row()
        .items_end()
        .h(px(Chrome::TAB))
        .px(px(Chrome::TAB_FILLET))
        .overflow_x_scroll()
        .track_scroll(&view.tab_scroll.handle)
        .children(chips);
    div().relative().flex().min_w(px(0.0)).child(opening.strip_probe()).child(strip)
}

pub(super) fn chips(
    view: &ChromeView,
    horizontal: bool,
    span: f32,
    opening: Option<&Opening>,
    cx: &mut Context<ChromeView>,
) -> Vec<gpui::Div> {
    let count = view.tabs.len();
    let mut chips = Vec::with_capacity(count);
    for index in 0..count {
        let tab = view.tabs[index].clone();
        let ground = opening.and_then(|opening| panel_ground(view, &tab, index, opening));
        let chip = chip(view, &tab, index, horizontal, span, ground, cx);
        chips.push(draggable_chip(chip, index, horizontal, view, cx));
    }
    chips
}

/// What a horizontal chip stands on, as VS Code's panel draws its tabs: the
/// selected one a folder tab of the terminal's own fill, the others plain on
/// the strip and parted by a short line where neither neighbour is selected.
/// Painted first, under the chip's face.
fn panel_ground(
    view: &ChromeView,
    tab: &Tab,
    index: usize,
    opening: &Opening,
) -> Option<AnyElement> {
    let ink = view.ink;
    let line = paint(ink.separator, ink.separator_alpha);
    if tab.selected {
        return Some(selected_tab(opening, view.terminal_fill(), line).into_any_element());
    }
    let parted = index > 0 && !view.tabs[index - 1].selected;
    parted.then(|| {
        div()
            .absolute()
            .left_0()
            .top(px((row(true) - Chrome::TAB_SEPARATOR) / 2.0))
            .w(px(Chrome::HAIRLINE))
            .h(px(Chrome::TAB_SEPARATOR))
            .bg(line)
            .into_any_element()
    })
}

/// A chip's height: a horizontal one stands [`Chrome::TAB_LIFT`] below the
/// strip's top, so the selected tab has sky above it.
fn row(horizontal: bool) -> f32 {
    if horizontal { Chrome::TAB - Chrome::TAB_LIFT } else { Chrome::TAB_SIDEBAR_ROW }
}

fn chip(
    view: &ChromeView,
    tab: &Tab,
    index: usize,
    horizontal: bool,
    span: f32,
    ground: Option<AnyElement>,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let row = row(horizontal);
    let chip = div()
        .group(chip_group(index))
        .relative()
        .flex()
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(row))
        .gap(px(Chrome::SPACE_INLINE))
        .children(ground)
        .child(tab_face(view, tab, index, horizontal, cx))
        .child(close_slot(view, index, row, tab.selected, cx))
        .children(tab.progress.map(|meter| meter_line(view, meter)));
    if horizontal {
        return chip.pl(px(Chrome::SPACE_INSET)).pr(px(Chrome::SPACE_INLINE));
    }
    // A column keeps its wash and edge rule.
    chip.w(px(span))
        .pl(px(Chrome::SPACE_GROUP))
        .pr(px(Chrome::SPACE_SMALL))
        .rounded(px(Chrome::ROW_RADIUS))
        .when(tab.selected, |chip| {
            chip.bg(rgb(view.ink.accent).opacity(Chrome::SELECTION_OPACITY))
                .child(rule(horizontal, view.ink))
        })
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
    let row = row(horizontal);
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
        // The field is the title, in the title's face (medium in the strip).
        Some(rename) => div()
            .flex_none()
            .text_size(px(Chrome::TITLE))
            .line_height(px(TITLE_LINE))
            .text_color(paint(color, alpha))
            .when(horizontal, |field| field.font_weight(FontWeight::MEDIUM))
            .child(rename.field.clone()),
        // An unselected title brightens under the pointer.
        None => title_text(&tab.title, color, alpha, horizontal).when(!tab.selected, |text| {
            let (ink, alpha) = (view.ink.text, view.ink.text_alpha);
            text.group_hover(chip_group(index), move |style| style.text_color(paint(ink, alpha)))
        }),
    };
    // A chip being renamed keeps the pointer for its field.
    let face = if editing.is_some() { face } else { chip_source(face, index, view.ink.accent) };
    let face =
        if horizontal { face.child(title) } else { face.flex_1().min_w(px(0.0)).child(title) };
    face.when(tab.waiting, |face| {
        face.child(div().flex_none().size(px(WAITING_DOT)).rounded_full().bg(rgb(view.ink.accent)))
    })
}

/// The dot after a title whose program asked for attention unwatched.
const WAITING_DOT: f32 = 6.0;
/// The thickness of a chip's progress line.
const METER_LINE: f32 = 2.0;

/// A program's progress along the chip's foot: as long as the part done,
/// or the whole chip, faint, when it gives no measure. Red when it failed,
/// amber while paused.
fn meter_line(view: &ChromeView, meter: Meter) -> gpui::Div {
    let ink = view.ink;
    let color = match meter.tone {
        MeterTone::Working => ink.accent,
        MeterTone::Failed => ink.danger,
        MeterTone::Paused => ink.warning,
    };
    let line = div().absolute().left_0().bottom_0().h(px(METER_LINE)).rounded_full();
    match meter.done {
        Some(done) => line.w(gpui::relative(f32::from(done.min(100)) / 100.0)).bg(rgb(color)),
        None => line.w_full().bg(rgb(color).opacity(0.4)),
    }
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
