//! A plugin's panel on a phone: the inset grouped list the host list is
//! ([`crate::grouped`]), so a plugin's screen is drawn as the app's own.
//!
//! A header row names a section and keeps its controls at its trailing
//! edge; the rows under it share one card until a divider or the next
//! header. A row is its leading mark, its title over its detail, and its
//! marks and buttons at the trailing edge. A row that is one button alone
//! is the section's own action, drawn as UIKit draws one: its mark and its
//! name in the accent. The panel's bar floats at the screen's foot in the
//! glass capsule the host list's search is. Pressing and holding a row asks
//! for its menu, as a secondary click does on a Mac.

use cordis_ui::panel::{Item, PanelEvent, TextStyle};
use cordis_ui::phone::Touch;
use gpui::{AnyElement, Context, ElementId, IntoElement, Window, div, prelude::*, px};

use super::{DOT, PanelView, panel_editor};
use crate::grouped::{self, ListInk};
use crate::icons::{Style, spinner};
use crate::paint::{SYSTEM_FONT, paint};

/// One section, as the panel's rows lay it out: its header row, and the
/// rows of its card, each with its index among the panel's rows.
struct Section<'a> {
    header: Option<(usize, &'a [Item])>,
    rows: Vec<(usize, &'a [Item])>,
}

fn sections(rows: &[Vec<Item>]) -> Vec<Section<'_>> {
    let mut out = Vec::new();
    let mut current: Option<Section> = None;
    for (index, items) in rows.iter().enumerate() {
        match items.first() {
            Some(Item::Header(_)) => {
                out.extend(current.take());
                current = Some(Section { header: Some((index, items)), rows: Vec::new() });
            }
            Some(Item::Divider) => out.extend(current.take()),
            _ => current
                .get_or_insert_with(|| Section { header: None, rows: Vec::new() })
                .rows
                .push((index, items)),
        }
    }
    out.extend(current);
    out
}

/// A row's parts, leading to trailing.
#[derive(Default)]
struct Parts<'a> {
    /// How many levels in: an outline's child.
    indent: usize,
    lead: Option<&'a Item>,
    /// The text or field the row is named by.
    title: Option<&'a Item>,
    detail: Vec<&'a str>,
    trailing: Vec<&'a Item>,
}

fn parts(items: &[Item]) -> Parts<'_> {
    let mut parts = Parts::default();
    // Before the title, after it (its detail follows), then the trailing edge.
    let mut stage = 0;
    for item in items {
        match (stage, item) {
            (_, Item::Spacer | Item::Header(_) | Item::Divider) => stage = 2,
            (0, Item::Indent) => parts.indent += 1,
            (0, Item::Symbol { .. } | Item::Dot { .. }) if parts.lead.is_none() => {
                parts.lead = Some(item)
            }
            (0, Item::Text { .. } | Item::Edit { .. }) => {
                parts.title = Some(item);
                stage = 1;
            }
            (1, Item::Text { text, style: TextStyle::Subtle, press: None, .. }) => {
                parts.detail.push(text)
            }
            _ => {
                stage = 2;
                parts.trailing.push(item);
            }
        }
    }
    parts
}

impl PanelView {
    pub(super) fn render_phone(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ink = ListInk::of(cx);
        let bottom = grouped::list_phone(cx).unwrap_or_default().bottom;
        let panel = self.panel.clone();
        let controls: Vec<AnyElement> =
            panel.toolbar.iter().filter_map(|item| self.phone_control(item, ink, cx)).collect();
        let dock = (!controls.is_empty()).then(|| grouped::dock(controls, bottom, ink));
        let body = match (&panel.empty, panel.rows.is_empty()) {
            (Some(empty), true) => div()
                .id("panel-empty")
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(grouped::mark(
                    self.symbols.as_deref(),
                    &empty.symbol,
                    None,
                    Style::Tile,
                    ink.subtle,
                ))
                .into_any_element(),
            _ => {
                let sections: Vec<AnyElement> = sections(&panel.rows)
                    .into_iter()
                    .map(|section| self.phone_section(section, ink, window, cx))
                    .collect();
                div()
                    .id("panel-list")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .px(px(Touch::MARGIN))
                    .pb(px(if dock.is_some() { Touch::MARGIN } else { bottom + Touch::MARGIN }))
                    .children(sections)
                    .into_any_element()
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(SYSTEM_FONT)
            .text_color(paint(ink.text.0, ink.text.1))
            .child(body)
            .children(dock)
            .into_any_element()
    }

    fn phone_section(
        &self,
        section: Section,
        ink: ListInk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let header = section.header.map(|(index, items)| {
            let name = match items.first() {
                Some(Item::Header(name)) => name.clone(),
                _ => String::new(),
            };
            let trailing = items
                .iter()
                .skip(1)
                .filter_map(|item| self.phone_trailing(item, ink, cx))
                .collect();
            div()
                .id(("panel-row", index))
                .debug_selector(move || format!("panel-row-{index}"))
                .child(grouped::header(name, trailing, ink))
        });
        let rows: Vec<AnyElement> = section
            .rows
            .iter()
            .enumerate()
            .map(|(at, (index, items))| self.phone_row(*index, items, at == 0, ink, window, cx))
            .collect();
        let card = (!rows.is_empty()).then(|| grouped::card(rows, ink));
        grouped::section(header.map(|header| div().child(header)), card).into_any_element()
    }

    fn phone_row(
        &self,
        index: usize,
        items: &[Item],
        first: bool,
        ink: ListInk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let [Item::Button { id, symbol, help, enabled }] = items {
            return self.phone_action(index, (id, symbol, help, *enabled), first, ink, cx);
        }
        let parts = parts(items);
        let level = Touch::HOST_TILE + Touch::ROW_GAP;
        let indent = parts.indent as f32 * level;
        let inset = Touch::MARGIN + indent + if parts.lead.is_some() { level } else { 0.0 };
        let press = match parts.title {
            Some(Item::Text { press: Some(id), .. }) => Some(id.clone()),
            _ => None,
        };
        let title = match parts.title {
            Some(Item::Edit { id, initial }) => panel_editor(id, initial, window, cx),
            Some(Item::Text { text, style, .. }) => {
                let detail = (!parts.detail.is_empty()).then(|| parts.detail.join("  ·  ").into());
                grouped::words(text.clone(), *style == TextStyle::Mono, detail, ink)
                    .into_any_element()
            }
            _ => div().flex_1().into_any_element(),
        };
        let line = grouped::row(("panel-row", index), !parts.detail.is_empty())
            .debug_selector(move || format!("panel-row-{index}"))
            .pl(px(Touch::MARGIN + indent))
            .children((!first).then(|| grouped::separator(inset, ink)))
            .children(parts.lead.and_then(|lead| self.phone_lead(lead, ink)))
            .child(title)
            .children(parts.trailing.iter().filter_map(|item| self.phone_trailing(item, ink, cx)));
        let Some(id) = press else { return line.into_any_element() };
        let (pressed, menu, held) = (id.clone(), id.clone(), id);
        line.role(gpui::Role::Button)
            .active(move |style| style.bg(paint(ink.pressed, 1.0)))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Press(pressed.clone()))))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(PanelEvent::Menu(menu.clone()));
                }),
            )
            .child(self.phone_held(held, cx))
            .into_any_element()
    }

    /// The section's own action, a row of its own: New Session.
    fn phone_action(
        &self,
        index: usize,
        (id, symbol, help, enabled): (&str, &str, &str, bool),
        first: bool,
        ink: ListInk,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let alpha = if enabled { 1.0 } else { Touch::DIMMED };
        let pressed = id.to_owned();
        let selector = format!("panel-{id}");
        grouped::row(("panel-row", index), false)
            .debug_selector(move || selector.clone())
            .role(gpui::Role::Button)
            .aria_label(help.to_owned())
            .children((!first).then(|| grouped::separator(grouped::TEXT_INSET, ink)))
            .child(grouped::tile(grouped::mark(
                self.symbols.as_deref(),
                symbol,
                None,
                Style::Row,
                (ink.accent, alpha),
            )))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(Touch::BODY))
                    .text_color(paint(ink.accent, alpha))
                    .child(help.to_owned()),
            )
            .when(enabled, |line| {
                line.active(move |style| style.bg(paint(ink.pressed, 1.0))).on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Press(pressed.clone()))),
                )
            })
            .into_any_element()
    }

    /// A row's leading mark, in a tile: in the accent unless its tone says
    /// otherwise, as the host list's globes are.
    fn phone_lead(&self, item: &Item, ink: ListInk) -> Option<AnyElement> {
        let mark = match item {
            Item::Symbol { name, tone, .. } => {
                let color = match tone {
                    cordis_ui::Tone::Secondary => (ink.accent, 1.0),
                    tone => ink.tone(*tone),
                };
                grouped::mark(self.symbols.as_deref(), name, None, Style::Row, color)
            }
            Item::Dot { color, .. } => dot(*color),
            _ => return None,
        };
        Some(grouped::tile(mark).into_any_element())
    }

    /// What sits at a row's or a header's trailing edge.
    fn phone_trailing(
        &self,
        item: &Item,
        ink: ListInk,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let symbols = self.symbols.as_deref();
        Some(match item {
            // The one in front, checked, as the host list checks it.
            Item::Symbol { name, .. } if name == "checkmark" => {
                grouped::mark(symbols, name, None, Style::Caption, (ink.accent, 1.0))
            }
            Item::Symbol { name, tone, .. } => {
                grouped::mark(symbols, name, None, Style::Row, ink.tone(*tone))
            }
            Item::Dot { color, .. } => dot(*color),
            Item::Text { text, .. } => div()
                .flex_none()
                .text_size(px(Touch::DETAIL))
                .text_color(paint(ink.subtle.0, ink.subtle.1))
                .child(text.clone())
                .into_any_element(),
            Item::Busy => busy(ink),
            Item::Button { id, symbol, help, enabled } => {
                // A disclosure is the list's chevron; an action is the accent's.
                let (style, (rgb, alpha)) = if symbol.starts_with("chevron.") {
                    (Style::Caption, ink.tertiary)
                } else if symbol == "xmark" {
                    (Style::Row, ink.subtle)
                } else {
                    (Style::Row, (ink.accent, 1.0))
                };
                let alpha = if *enabled { alpha } else { alpha * Touch::DIMMED };
                let mark = grouped::mark(symbols, symbol, None, style, (rgb, alpha));
                self.phone_button(id, help, *enabled, mark, cx).into_any_element()
            }
            Item::Edit { .. } | Item::Spacer | Item::Header(_) | Item::Divider | Item::Indent => {
                return None;
            }
        })
    }

    /// A control of the panel's bar, in the capsule at the foot: drawn as
    /// a bar's buttons are.
    fn phone_control(
        &self,
        item: &Item,
        ink: ListInk,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let symbols = self.symbols.as_deref();
        Some(match item {
            Item::Button { id, symbol, help, enabled } => {
                let alpha = if *enabled { ink.text.1 } else { ink.text.1 * Touch::DIMMED };
                let mark = grouped::mark(symbols, symbol, None, Style::Bar, (ink.text.0, alpha));
                self.phone_button(id, help, *enabled, mark, cx).into_any_element()
            }
            Item::Symbol { name, tone, .. } => div()
                .flex_none()
                .size(px(Touch::TARGET))
                .flex()
                .items_center()
                .justify_center()
                .child(grouped::mark(symbols, name, None, Style::Bar, ink.tone(*tone)))
                .into_any_element(),
            Item::Busy => busy(ink),
            _ => return None,
        })
    }

    fn phone_button(
        &self,
        id: &str,
        help: &str,
        enabled: bool,
        mark: AnyElement,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let pressed = id.to_owned();
        let selector = format!("panel-{id}");
        grouped::button(ElementId::Name(format!("panel-{id}").into()), help.to_owned(), mark)
            .debug_selector(move || selector.clone())
            // A button in a pressable row is its own press, never the
            // row's as well; a disabled one's goes nowhere.
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                if enabled {
                    cx.emit(PanelEvent::Press(pressed.clone()));
                }
            }))
    }

    /// Pressed and held, the row asks for its menu.
    fn phone_held(&self, id: String, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.weak_entity();
        grouped::held(move |_, cx| {
            let _ = owner.update(cx, |_, cx| cx.emit(PanelEvent::Menu(id.clone())));
        })
    }
}

fn dot(color: u32) -> AnyElement {
    div().flex_none().size(px(DOT)).rounded_full().bg(paint(color, 1.0)).into_any_element()
}

/// Work under way, where the control that started it was.
fn busy(ink: ListInk) -> AnyElement {
    div()
        .flex_none()
        .size(px(Touch::TARGET))
        .flex()
        .items_center()
        .justify_center()
        .child(spinner(ink.subtle.0, ink.subtle.1))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(id: &str) -> Item {
        Item::Text { text: id.into(), style: TextStyle::Body, press: Some(id.into()), help: None }
    }

    /// Headers start sections, dividers end them, and the rows between
    /// share a card.
    #[test]
    fn rows_fall_into_the_sections_their_headers_and_dividers_make() {
        let rows = vec![
            vec![press("loose")],
            vec![Item::Header("Shell".into())],
            vec![press("shell")],
            vec![Item::Divider],
            vec![
                Item::Header("Sessions".into()),
                Item::Spacer,
                Item::button("r", "arrow.clockwise", "Refresh"),
            ],
            vec![press("work")],
            vec![press("play")],
        ];
        let laid: Vec<(Option<usize>, Vec<usize>)> = sections(&rows)
            .into_iter()
            .map(|section| {
                (
                    section.header.map(|(index, _)| index),
                    section.rows.iter().map(|(index, _)| *index).collect(),
                )
            })
            .collect();
        assert_eq!(laid, [(None, vec![0]), (Some(1), vec![2]), (Some(4), vec![5, 6])]);
    }

    /// A session's row: its name over its windows, then what can be done.
    #[test]
    fn a_row_is_its_mark_its_title_over_its_detail_then_its_controls() {
        let items = vec![
            Item::Indent,
            Item::Symbol { name: "terminal".into(), tone: cordis_ui::Tone::Secondary, help: None },
            press("work"),
            Item::text("2 windows", TextStyle::Subtle),
            Item::Symbol { name: "checkmark".into(), tone: cordis_ui::Tone::Secondary, help: None },
            Item::Spacer,
            Item::button("end", "xmark", "End"),
        ];
        let parts = parts(&items);
        assert_eq!(parts.indent, 1);
        assert!(matches!(parts.lead, Some(Item::Symbol { name, .. }) if name == "terminal"));
        assert!(matches!(parts.title, Some(Item::Text { text, .. }) if text == "work"));
        assert_eq!(parts.detail, ["2 windows"]);
        assert_eq!(parts.trailing.len(), 2);
    }
}
