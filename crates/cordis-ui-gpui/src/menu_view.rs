//! A plugin's [`Panel`] drawn as a menu over the status bar, from the parts
//! the host picker is made of ([`crate::menu`]): its rows are the picker's
//! rows, and its toolbar is the picker's footer of icon buttons.
//!
//! The view holds no state of the plugin's. The host hands it the panel the
//! plugin last sent and forwards each [`PanelEvent`] back.

use std::sync::Arc;

use gpui::{AnyElement, Context, EventEmitter, MouseButton, Render, Window, div, prelude::*, px};

use crate::icons::{Style, Symbols, named_symbol};
use crate::menu::{
    MENU_DIVIDER, MenuText, menu_action, menu_body, menu_divider, menu_dot, menu_footer,
    menu_height, menu_label, menu_line, menu_list, menu_row, menu_section,
};
use crate::paint::{UI_ROW, paint, tip};
use crate::panel_view::{panel_busy, panel_mark};
use crate::view::Ink;
use cordis_ui::panel::{Item, Panel, PanelEvent, TextStyle};

pub struct MenuView {
    pub panel: Panel,
    pub ink: Ink,
    pub symbols: Option<Arc<dyn Symbols>>,
}

impl EventEmitter<PanelEvent> for MenuView {}

/// How tall `panel` draws as a menu, its list shown up to `max_list` points.
pub fn menu_view_height(panel: &Panel, max_list: f32) -> f32 {
    let list = if panel.rows.is_empty() {
        UI_ROW
    } else {
        panel
            .rows
            .iter()
            .map(
                |row| if matches!(row.as_slice(), [Item::Divider]) { MENU_DIVIDER } else { UI_ROW },
            )
            .sum()
    };
    menu_height(list, false, !panel.toolbar.is_empty(), max_list)
}

impl MenuView {
    pub fn new(ink: Ink, symbols: Option<Arc<dyn Symbols>>) -> Self {
        Self { panel: Panel::default(), ink, symbols }
    }

    /// Draws `panel` from now on.
    pub fn show(&mut self, panel: Panel, cx: &mut Context<Self>) {
        if panel != self.panel {
            self.panel = panel;
            cx.notify();
        }
    }

    fn item(
        &self,
        key: String,
        item: &Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ink = self.ink;
        let symbols = self.symbols.as_deref();
        let named = |key: String| gpui::ElementId::Name(key.into());
        match item {
            Item::Text { text, style, press, help } => {
                let kind = match style {
                    TextStyle::Body => MenuText::Title,
                    TextStyle::Subtle => MenuText::Detail,
                    TextStyle::Mono => MenuText::Mono,
                };
                let label = menu_label(ink, text, kind).id(named(key));
                let label = match help {
                    Some(help) => label.tooltip(tip(help.clone(), ink)),
                    None => label,
                };
                match press {
                    // Pressable text outside a row (in the footer) is its own button.
                    Some(id) => {
                        let id = id.clone();
                        label
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(PanelEvent::Press(id.clone()))
                            }))
                            .into_any_element()
                    }
                    None => label.into_any_element(),
                }
            }
            Item::Symbol { name, tone, help } => {
                let (rgb, alpha) = ink.tone(*tone);
                let mark = div().id(named(key)).flex_none().child(named_symbol(
                    symbols,
                    name,
                    Style::Symbol,
                    rgb,
                    alpha,
                ));
                match help {
                    Some(help) => mark.tooltip(tip(help.clone(), ink)).into_any_element(),
                    None => mark.into_any_element(),
                }
            }
            Item::Dot { color, help } => {
                let dot = menu_dot(Some(paint(*color, 1.0))).id(named(key));
                match help {
                    Some(help) => dot
                        .role(gpui::Role::Image)
                        .aria_label(help.clone())
                        .tooltip(tip(help.clone(), ink))
                        .into_any_element(),
                    None => dot.into_any_element(),
                }
            }
            Item::Button { id, symbol, help, enabled } => {
                let pressed = id.clone();
                menu_action(
                    named(format!("menu-{id}")),
                    "menu-action",
                    help,
                    panel_mark(symbols, symbol, None, true, ink),
                    *enabled,
                    ink,
                    cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Press(pressed.clone()))),
                )
                .debug_selector({
                    let id = id.clone();
                    move || format!("menu-{id}")
                })
                .into_any_element()
            }
            Item::Edit { id, initial } => {
                crate::panel_view::panel_editor(id, initial, ink, window, cx)
            }
            Item::Busy => panel_busy(ink),
            Item::Spacer => div().flex_1().into_any_element(),
            Item::Indent => div().flex_none().w(px(UI_ROW)).into_any_element(),
            Item::Header(text) => menu_section(ink, text).into_any_element(),
            Item::Divider => div()
                .flex_1()
                .h(px(cordis_ui::Chrome::HAIRLINE))
                .bg(paint(ink.separator, ink.separator_alpha))
                .into_any_element(),
        }
    }

    /// One row: chosen as a whole when it has pressable text, as the picker's
    /// hosts are; a secondary click on it reports the same id.
    fn row(
        &self,
        index: usize,
        items: &[Item],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if matches!(items, [Item::Divider]) {
            return menu_divider(self.ink).into_any_element();
        }
        let cells: Vec<AnyElement> = items
            .iter()
            .enumerate()
            .map(|(at, item)| self.item(format!("menu-{index}-{at}"), item, window, cx))
            .collect();
        let press = items.iter().find_map(|item| match item {
            Item::Text { press: Some(id), .. } => Some(id.clone()),
            _ => None,
        });
        match press {
            Some(id) if !matches!(items.first(), Some(Item::Header(_))) => {
                let menu = id.clone();
                menu_row(
                    ("menu-row", index),
                    "menu-row",
                    false,
                    self.ink,
                    cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Press(id.clone()))),
                )
                .debug_selector(move || format!("menu-row-{index}"))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(PanelEvent::Menu(menu.clone()));
                        cx.stop_propagation();
                    }),
                )
                .children(cells)
                .into_any_element()
            }
            _ => menu_line(("menu-line", index)).children(cells).into_any_element(),
        }
    }
}

impl Render for MenuView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.panel.clone();
        let rows: Vec<AnyElement> = match (&panel.empty, panel.rows.is_empty()) {
            (Some(empty), true) => vec![
                menu_line("menu-empty")
                    .justify_center()
                    .child(menu_label(self.ink, &empty.title, MenuText::Detail))
                    .into_any_element(),
            ],
            _ => panel
                .rows
                .iter()
                .enumerate()
                .map(|(index, row)| self.row(index, row, window, cx))
                .collect(),
        };
        let footer = (!panel.toolbar.is_empty()).then(|| {
            menu_footer(self.ink).children(
                panel
                    .toolbar
                    .iter()
                    .enumerate()
                    .map(|(at, item)| self.item(format!("menu-bar-{at}"), item, window, cx))
                    .collect::<Vec<_>>(),
            )
        });
        menu_body(None, menu_list("menu-rows", rows), footer)
            .font_family(crate::paint::SYSTEM_FONT)
            .text_color(paint(self.ink.text, self.ink.text_alpha))
    }
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use gpui::{TestAppContext, size};

    use super::*;

    fn ink() -> Ink {
        Ink {
            text: 0xFFFFFF,
            subtle: 0xFFFFFF,
            separator: 0xFFFFFF,
            accent: 0x007AFF,
            surface: 0x1E1E1E,
            presence: 0x30D158,
            warning: 0xFF9F0A,
            danger: 0xFF453A,
            text_alpha: 0.85,
            subtle_alpha: 0.55,
            separator_alpha: 0.10,
            contrast: None,
        }
    }

    fn jobs() -> Panel {
        Panel {
            toolbar: vec![
                Item::Dot { color: 0x30D158, help: None },
                Item::text("2 running", TextStyle::Body),
                Item::Spacer,
                Item::button("refresh", "arrow.clockwise", "Refresh"),
                Item::Button {
                    id: "clear".into(),
                    symbol: "trash".into(),
                    help: "Clear".into(),
                    enabled: false,
                },
            ],
            rows: vec![
                vec![Item::Header("Active".into())],
                vec![
                    Item::Dot { color: 0x0A84FF, help: Some("Running".into()) },
                    Item::Text {
                        text: "molab".into(),
                        style: TextStyle::Body,
                        press: Some("open:0".into()),
                        help: None,
                    },
                    Item::Spacer,
                    Item::button("more:0", "chevron.right", "Details"),
                ],
                vec![Item::Divider],
            ],
            empty: None,
        }
    }

    #[test]
    fn a_menu_is_as_tall_as_its_rows_and_footer_until_the_cap() {
        let panel = jobs();
        let footer = cordis_ui::Chrome::SPACE_SMALL * 2.0 + cordis_ui::Chrome::HAIRLINE + UI_ROW;
        let frame = cordis_ui::Chrome::HAIRLINE * 2.0 + cordis_ui::Chrome::SPACE_SMALL * 2.0;
        assert_eq!(menu_view_height(&panel, 1000.0), frame + UI_ROW * 2.0 + MENU_DIVIDER + footer);
        assert_eq!(menu_view_height(&panel, UI_ROW), frame + UI_ROW + footer);
    }

    #[gpui::test]
    fn a_row_a_footer_button_and_a_row_button_each_report_their_own_id(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut view = MenuView::new(ink(), None);
            view.show(jobs(), cx);
            view
        });
        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update(|_, cx| {
            let heard = heard.clone();
            cx.subscribe(&view, move |_, event: &PanelEvent, _| {
                heard.borrow_mut().push(event.clone())
            })
            .detach();
        });
        cx.simulate_resize(size(px(380.0), px(240.0)));
        cx.run_until_parked();
        for selector in ["menu-row-1", "menu-more:0", "menu-refresh", "menu-clear"] {
            let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} drawn"));
            cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        }
        assert_eq!(
            *heard.borrow(),
            [
                PanelEvent::Press("open:0".into()),
                PanelEvent::Press("more:0".into()),
                PanelEvent::Press("refresh".into()),
            ],
            "a disabled button reports nothing"
        );
    }
}
