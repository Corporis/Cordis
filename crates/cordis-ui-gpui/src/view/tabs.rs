//! The tab strip: chips, their faces and close boxes, and the add button.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Element, ElementId, FocusHandle, FontWeight,
    GlobalElementId, InspectorElementId, IntoElement, KeyDownEvent, LayoutId, MouseButton, Pixels,
    Role, SharedString, Stateful, Window, canvas, div, prelude::*, px, rgb,
};

use super::drag::{chip_source, draggable_chip};
use super::tab_shape::{Opening, selected_tab};
use super::{ChromeEvent, ChromeView};
use crate::icons::{Icon, Style, icon, named_symbol};
use crate::paint::{HOVER_OPACITY, TITLE_LINE, hit, paint, rule, tip};
use cordis_ui::{Chrome, Meter, MeterTone, Placement, Rect, Tab};

pub(super) struct TabKeyboard {
    pub(super) index: usize,
    focus: FocusHandle,
}

impl ChromeView {
    /// Give the Windows tab strip the keyboard, including when leaving Zen.
    pub fn focus_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace.caption_buttons || self.tabs.is_empty() {
            return;
        }
        self.workspace.zen = false;
        self.workspace.tab_bar = true;
        let index = self.tabs.iter().position(|tab| tab.selected).unwrap_or(0);
        let keyboard = self
            .tab_scroll
            .keyboard
            .get_or_insert_with(|| TabKeyboard { index, focus: cx.focus_handle() });
        keyboard.index = index;
        self.tab_scroll.revealed = None;
        window.focus(&keyboard.focus, cx);
        cx.notify();
    }

    pub fn tabs_have_focus(&self, window: &Window) -> bool {
        self.tab_keyboard_index(window).is_some()
    }

    pub(super) fn tab_keyboard_index(&self, window: &Window) -> Option<usize> {
        self.tab_scroll
            .keyboard
            .as_ref()
            .filter(|tabs| tabs.focus.is_focused(window))
            .map(|tabs| tabs.index)
    }

    fn navigate_tabs(
        &mut self,
        event: &KeyDownEvent,
        horizontal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.tab_keyboard_index(window).filter(|&index| index < self.tabs.len())
        else {
            return;
        };
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if (key == "menu" && !mods.modified()) || (key == "f10" && mods == gpui::Modifiers::shift())
        {
            let handle = &self.tab_scroll.handle;
            if let Some(tab) = handle.bounds_for_item(index) {
                let viewport = handle.bounds();
                let corner = tab.bottom_left() + handle.offset();
                let x = corner.x.clamp(viewport.left(), viewport.right());
                let y = corner.y.clamp(viewport.top(), viewport.bottom());
                self.send(ChromeEvent::TabMenuAt { index, x: f32::from(x), y: f32::from(y) }, cx);
                cx.stop_propagation();
            }
            return;
        }
        if mods.modified() {
            return;
        }
        let count = self.tabs.len();
        let next = match key {
            "home" => 0,
            "end" => count - 1,
            "left" if horizontal => (index + count - 1) % count,
            "right" if horizontal => (index + 1) % count,
            "up" if !horizontal => (index + count - 1) % count,
            "down" if !horizontal => (index + 1) % count,
            _ => return,
        };
        if let Some(keyboard) = &mut self.tab_scroll.keyboard {
            keyboard.index = next;
        }
        cx.stop_propagation();
        cx.notify();
    }
}

pub(super) fn keyboard_tabs(
    strip: Stateful<gpui::Div>,
    view: &ChromeView,
    horizontal: bool,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    strip.when(view.workspace.caption_buttons, |strip| {
        strip
            .role(Role::TabList)
            .aria_label("Terminal tabs")
            .aria_orientation(if horizontal {
                gpui::Orientation::Horizontal
            } else {
                gpui::Orientation::Vertical
            })
            .on_key_down(cx.listener(move |view, event, window, cx| {
                view.navigate_tabs(event, horizontal, window, cx)
            }))
    })
}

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
    let strip = keyboard_tabs(strip, view, true, cx);
    div().relative().flex().min_w(px(0.0)).child(opening.strip_probe()).child(strip).children(
        view.workspace.caption_buttons.then(|| overflow_probe(view, Placement::Horizontal, cx)),
    )
}

/// Reads the scroll limits after the strip or column has been laid out.
/// A horizontal menu takes one button from the available width. Add that
/// space back to the test for overflow so the button can disappear again.
pub(super) fn overflow_probe(
    view: &ChromeView,
    placement: Placement,
    cx: &Context<ChromeView>,
) -> impl IntoElement {
    let handle = view.tab_scroll.handle.clone();
    let shown = view.tab_scroll.overflow == Some(placement);
    let chrome = cx.entity().downgrade();
    canvas(
        move |_, _, cx| {
            let max = handle.max_offset();
            let horizontal = placement == Placement::Horizontal;
            let extra = if horizontal && shown { px(Chrome::TAB) } else { px(0.0) };
            let remaining = if horizontal { max.x - extra } else { max.y };
            let overflow = remaining > px(0.5);
            if shown != overflow {
                let chrome = chrome.clone();
                cx.defer(move |cx| {
                    let _ = chrome.update(cx, |view, cx| {
                        view.tab_scroll.overflow = overflow.then_some(placement);
                        view.tab_scroll.revealed = None;
                        cx.notify();
                    });
                });
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size(px(0.0))
}

pub(super) fn tabs_menu_button(
    view: &ChromeView,
    placement: Placement,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let row = row(placement == Placement::Horizontal);
    let bounds = Rc::new(Cell::new(None));
    let anchor = bounds.clone();
    let ink = view.chrome_ink(cx);
    hit(
        "tabs-menu",
        "tabs-menu",
        false,
        ink,
        cx.listener(move |view, _: &ClickEvent, _, cx| {
            if let Some(anchor) = anchor.get() {
                cx.stop_propagation();
                view.send(ChromeEvent::TabsMenu { anchor, placement }, cx);
            }
        }),
    )
    .aria_label("Open Tabs")
    .tooltip(tip("Open Tabs", ink))
    .relative()
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .w(px(Chrome::TAB))
    .h(px(row))
    .child(icon(view.symbols.as_deref(), Icon::List, Style::Symbol, ink.subtle, ink.subtle_alpha))
    .child(
        canvas(
            move |rect, _, _| {
                bounds.set(Some(Rect {
                    x: f32::from(rect.left()),
                    y: f32::from(rect.top()),
                    width: f32::from(rect.size.width),
                    height: f32::from(rect.size.height),
                }));
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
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
        let ground = opening.and_then(|opening| panel_ground(view, &tab, index, opening, cx));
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
    cx: &gpui::App,
) -> Option<AnyElement> {
    let ink = view.ink(cx);
    let line = paint(ink.separator, ink.separator_alpha);
    if tab.selected {
        return Some(selected_tab(opening, view.selected_tab_fill(cx), line).into_any_element());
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
        .debug_selector(move || format!("tab-chip-{index}"))
        .group(chip_group(index))
        .relative()
        .flex()
        .flex_row()
        .items_center()
        .h(px(row))
        .gap(px(Chrome::SPACE_INLINE))
        .children(ground)
        .child(tab_face(view, tab, index, horizontal, cx))
        .child(tab_control(view, horizontal, close_slot(view, index, row, tab.selected, cx)))
        .children(tab.progress.map(|meter| meter_line(view, meter, cx)));
    if horizontal {
        return chip
            .min_w(px(Chrome::TAB_MIN_WIDTH))
            .max_w(px(Chrome::TAB_MAX_WIDTH))
            .pl(px(Chrome::SPACE_INSET))
            .pr(px(Chrome::SPACE_INLINE))
            .when(tab.selected && view.ink(cx).contrast.is_some(), |chip| {
                chip.child(
                    rule(horizontal, view.ink(cx))
                        .id("contrast-tab-rule")
                        .debug_selector(|| "contrast-tab-rule".to_owned()),
                )
            });
    }
    // A column keeps its wash and edge rule.
    chip.flex_none()
        .w(px(span))
        .pl(px(Chrome::SPACE_GROUP))
        .pr(px(Chrome::SPACE_SMALL))
        .rounded(px(view.ink(cx).radius.row))
        .when(tab.selected, |chip| {
            chip.when(view.ink(cx).contrast.is_none(), |chip| {
                chip.bg(rgb(view.ink(cx).accent).opacity(Chrome::SELECTION_OPACITY))
            })
            .child(rule(horizontal, view.ink(cx)))
        })
}

fn tab_face(
    view: &ChromeView,
    tab: &Tab,
    index: usize,
    horizontal: bool,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.chrome_ink(cx);
    let (color, alpha) =
        if tab.selected { (ink.text, ink.text_alpha) } else { (ink.subtle, ink.subtle_alpha) };
    let row = row(horizontal);
    let mut label = tab.title.clone();
    if let Some((_, status)) = &tab.indicator {
        label.push_str(", ");
        label.push_str(status);
    }
    if tab.waiting {
        label.push_str(", Unread notification");
    }
    let face = div()
        .id(("tab", index))
        .role(Role::Tab)
        .aria_label(label.clone())
        .aria_selected(tab.selected)
        .debug_selector(move || format!("tab-{index}"))
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            cx.stop_propagation();
            let activate = this.workspace.caption_buttons && event.is_keyboard();
            this.send(
                if activate { ChromeEvent::ActivateTab(index) } else { ChromeEvent::Select(index) },
                cx,
            );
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
        .flex_auto()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_INLINE))
        .h(px(row))
        .when_some(
            view.tab_scroll.keyboard.as_ref().filter(|tabs| tabs.index == index),
            |face, tabs| {
                let ring = paint(view.ink(cx).accent, 1.0);
                face.track_focus(&tabs.focus)
                    .border_t_1()
                    .border_color(gpui::transparent_black())
                    .focus(move |style| style.border_color(ring))
            },
        );
    let mark = if let Some((color, _)) = &tab.indicator {
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(Chrome::TAB_INDICATOR))
            .child(div().size(px(Chrome::TAB_DOT)).rounded_full().bg(rgb(*color)))
            .into_any_element()
    } else if tab.symbol.is_empty() {
        icon(view.symbols.as_deref(), Icon::Terminal, Style::Symbol, color, alpha)
    } else {
        named_symbol(view.symbols.as_deref(), &tab.symbol, Style::Symbol, color, alpha)
    };
    let face = face.child(tab_control(view, horizontal, mark));
    let editing = view.renaming.as_ref().filter(|rename| rename.index == index);
    let title = match editing {
        // The field is the title, in the title's face (medium in the strip).
        Some(rename) => div()
            .min_w(px(0.0))
            .overflow_hidden()
            .when(view.workspace.caption_buttons, |field| {
                if horizontal {
                    // Keep the chip's width steady while its text is edited.
                    field.w(px(Chrome::TAB_TITLE_WIDTH))
                } else {
                    field.flex().flex_1()
                }
            })
            .text_size(px(Chrome::TITLE))
            .line_height(px(TITLE_LINE))
            .text_color(paint(color, alpha))
            .when(horizontal, |field| field.font_weight(FontWeight::MEDIUM))
            .child(rename.field.clone()),
        // An unselected title brightens under the pointer.
        None => title_text(&tab.title, color, alpha, horizontal).when(!tab.selected, |text| {
            text.group_hover(chip_group(index), move |style| {
                style.text_color(paint(ink.text, ink.text_alpha))
            })
        }),
    };
    // A chip being renamed keeps the pointer for its field.
    let face = if editing.is_some() {
        face
    } else {
        chip_source(face, index, view.ink(cx).accent).tooltip(tip(label, ink))
    };
    face.child(title).when(tab.waiting, |face| {
        let bell = icon(view.symbols.as_deref(), Icon::Bell, Style::Accessory, color, alpha);
        face.child(tab_control(view, horizontal, bell))
    })
}

/// The thickness of a chip's progress line.
const METER_LINE: f32 = 2.0;

/// A program's progress along the chip's foot: as long as the part done,
/// or the whole chip, faint, when it gives no measure. Red when it failed,
/// amber while paused; files pasted on their way are an upload's colour, as
/// the file browser draws one.
fn meter_line(view: &ChromeView, meter: Meter, cx: &gpui::App) -> gpui::Div {
    let ink = view.ink(cx);
    let color = match meter.tone {
        MeterTone::Working => ink.accent,
        MeterTone::Failed => ink.danger,
        MeterTone::Paused => ink.warning,
        MeterTone::Sending => ink.presence,
    };
    let line = div().absolute().left_0().bottom_0().h(px(METER_LINE)).rounded_full();
    match meter.done {
        Some(done) => line.w(gpui::relative(f32::from(done.min(100)) / 100.0)).bg(rgb(color)),
        None => line.w_full().bg(rgb(color).opacity(Chrome::METER_TRACK_OPACITY)),
    }
}

fn tab_control(view: &ChromeView, horizontal: bool, child: impl IntoElement) -> AnyElement {
    let child = child.into_any_element();
    if horizontal && view.workspace.caption_buttons {
        UnclippedTabControl(child).into_any()
    } else {
        child
    }
}

/// Keep the content's layout space while it scrolls. A clipped icon or close
/// button is left out of the paint and hit-testing passes until it fits again.
struct UnclippedTabControl(AnyElement);

impl Element for UnclippedTabControl {
    type RequestLayoutState = ();
    type PrepaintState = bool;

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
        (self.0.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let clip = window.content_mask().bounds;
        let visible = bounds.left() >= clip.left() && bounds.right() <= clip.right();
        if visible {
            self.0.prepaint(window, cx);
        }
        visible
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        visible: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        if *visible {
            self.0.paint(window, cx);
        }
    }
}

fn title_text(title: &str, color: u32, alpha: f32, medium: bool) -> gpui::Div {
    let mut text = div()
        .min_w(px(0.0))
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
    let ink = view.chrome_ink(cx);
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
        .rounded(px(ink.radius.row))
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
    let ink = view.chrome_ink(cx);
    hit(
        "new-tab",
        "new-tab",
        false,
        ink,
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
    .h(px(row))
    .child(icon(
        view.symbols.as_deref(),
        Icon::Plus,
        Style::Symbol,
        ink.subtle,
        ink.subtle_alpha,
    ))
}
