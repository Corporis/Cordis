//! GPUI paint of a plugin's [`Panel`], as the Mac's plugin lists draw:
//! a bar of controls, a hairline, then the rows; a quiet mark when empty.
//!
//! The view holds no state of the plugin's. The host hands it the panel
//! the plugin last returned and forwards each [`PanelEvent`] back.

use std::sync::Arc;

use gpui::{AnyElement, Context, EventEmitter, IntoElement, Render, Window, div, prelude::*, px};

use crate::Chrome;
use crate::form::Tone;
use crate::icons::{Style, Symbols, named_symbol as named, spinner};
use crate::panel::{Item, Panel, PanelEvent, TextStyle};
use crate::view::{HOVER_OPACITY, Ink, SYSTEM_FONT, UI_ROW, paint, tip};

/// `NSColor.systemRed` in dark.
const DANGER: u32 = 0xFF453A;
/// `.monospaced()` on the system font.
const MONO_FONT: &str = "SF Mono";

pub struct PanelView {
    pub panel: Panel,
    pub ink: Ink,
    pub symbols: Option<Arc<dyn Symbols>>,
}

impl EventEmitter<PanelEvent> for PanelView {}

impl PanelView {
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

    fn tone(&self, tone: Tone) -> (u32, f32) {
        match tone {
            Tone::Secondary => (self.ink.subtle, self.ink.subtle_alpha),
            Tone::Warning => (self.ink.warning, 1.0),
            Tone::Danger => (DANGER, 1.0),
        }
    }

    fn item(&self, key: String, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let ink = self.ink;
        let symbols = self.symbols.as_deref();
        match item {
            Item::Text { text, style, press, help } => {
                let (rgb, alpha) = match style {
                    TextStyle::Subtle => (ink.subtle, ink.subtle_alpha),
                    TextStyle::Body | TextStyle::Mono => (ink.text, ink.text_alpha),
                };
                let label = div()
                    .id(gpui::ElementId::Name(key.into()))
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(Chrome::DETAIL))
                    .text_color(paint(rgb, alpha))
                    .when(*style == TextStyle::Mono, |text| text.font_family(MONO_FONT))
                    .child(text.clone());
                let label = match help {
                    Some(help) => label.tooltip(tip(help.clone(), ink)),
                    None => label,
                };
                match press {
                    Some(id) => {
                        let id = id.clone();
                        label
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(PanelEvent::Press(id.clone()))
                            }))
                            .into_any_element()
                    }
                    None => label.into_any_element(),
                }
            }
            Item::Symbol { name, tone, help } => {
                let (rgb, alpha) = self.tone(*tone);
                let mark = div().id(gpui::ElementId::Name(key.into())).flex_none().child(named(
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
            Item::Button { id, symbol, help, enabled } => {
                let alpha = if *enabled { ink.subtle_alpha } else { ink.subtle_alpha * 0.4 };
                let pressed = id.clone();
                div()
                    .id(gpui::ElementId::Name(format!("panel-{id}").into()))
                    .debug_selector({
                        let id = id.clone();
                        move || format!("panel-{id}")
                    })
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(UI_ROW))
                    .rounded(px(Chrome::ROW_RADIUS))
                    .child(named(symbols, symbol, Style::Symbol, ink.subtle, alpha))
                    .tooltip(tip(help.clone(), ink))
                    .when(*enabled, |button| {
                        button.hover(|style| style.bg(paint(ink.text, HOVER_OPACITY))).on_click(
                            cx.listener(move |_, _, _, cx| {
                                cx.emit(PanelEvent::Press(pressed.clone()))
                            }),
                        )
                    })
                    .into_any_element()
            }
            Item::Busy => div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(UI_ROW))
                .child(spinner(ink.subtle, ink.subtle_alpha))
                .into_any_element(),
            Item::Spacer => div().flex_1().into_any_element(),
        }
    }
}

impl Render for PanelView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ink = self.ink;
        let panel = self.panel.clone();
        // Stays up when the list is empty, so its controls are always there.
        let bar: Vec<AnyElement> = panel
            .toolbar
            .iter()
            .enumerate()
            .map(|(at, item)| self.item(format!("bar-{at}"), item, cx))
            .collect();
        let body = match (&panel.empty, panel.rows.is_empty()) {
            (Some(empty), true) => {
                div().id("panel-empty").flex_1().flex().items_center().justify_center().child(
                    div()
                        .id("panel-quiet")
                        .child(named(
                            self.symbols.as_deref(),
                            &empty.symbol,
                            Style::Tile,
                            ink.subtle,
                            ink.subtle_alpha,
                        ))
                        .tooltip(tip(empty.title.clone(), ink)),
                )
            }
            _ => {
                let rows: Vec<AnyElement> = panel
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(row, items)| {
                        let cells: Vec<AnyElement> = items
                            .iter()
                            .enumerate()
                            .map(|(at, item)| self.item(format!("row-{row}-{at}"), item, cx))
                            .collect();
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(Chrome::SPACE_INLINE))
                            .min_h(px(UI_ROW))
                            .children(cells)
                            .into_any_element()
                    })
                    .collect();
                div()
                    .id("panel-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .p(px(Chrome::SPACE_GROUP))
                    .flex()
                    .flex_col()
                    .gap(px(Chrome::SPACE_INLINE))
                    .children(rows)
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(SYSTEM_FONT)
            .text_size(px(Chrome::DETAIL))
            .text_color(paint(ink.text, ink.text_alpha))
            .child(
                div()
                    .flex_none()
                    .h(px(UI_ROW + Chrome::SPACE_GROUP))
                    .px(px(Chrome::SPACE_GROUP))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(Chrome::SPACE_TIGHT))
                    .bg(paint(ink.surface, 1.0))
                    .children(bar),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(Chrome::HAIRLINE))
                    .bg(paint(ink.separator, ink.separator_alpha)),
            )
            .child(body)
    }
}

#[cfg(all(test, feature = "test-support"))]
mod clicks {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Modifiers, TestAppContext, size};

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
            text_alpha: 0.85,
            subtle_alpha: 0.55,
            separator_alpha: 0.10,
        }
    }

    #[gpui::test]
    fn a_button_or_pressable_text_reports_its_id(cx: &mut TestAppContext) {
        let panel = Panel {
            toolbar: vec![Item::button("refresh", "arrow.clockwise", "Refresh")],
            rows: vec![vec![
                Item::Text {
                    text: "8000".into(),
                    style: TextStyle::Mono,
                    press: Some("open-8000".into()),
                    help: Some("Open".into()),
                },
                Item::Spacer,
                Item::Button {
                    id: "off".into(),
                    symbol: "xmark".into(),
                    help: "Close".into(),
                    enabled: false,
                },
                Item::button("close-8000", "xmark", "Close"),
            ]],
            empty: None,
        };
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut view = PanelView::new(ink(), None);
            view.show(panel, cx);
            view
        });
        cx.simulate_resize(size(px(280.0), px(400.0)));
        cx.run_until_parked();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = seen.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &PanelEvent, _| {
                sink.borrow_mut().push(event.clone())
            })
            .detach();
        });
        for selector in ["panel-refresh", "panel-off", "panel-close-8000"] {
            let bounds = cx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector}"));
            cx.simulate_click(bounds.center(), Modifiers::default());
            cx.run_until_parked();
        }
        // The row's text starts at the list's inset.
        let text = gpui::point(px(Chrome::SPACE_GROUP + 6.0), px(UI_ROW + 20.0));
        cx.simulate_click(text, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            *seen.borrow(),
            [
                PanelEvent::Press("refresh".into()),
                PanelEvent::Press("close-8000".into()),
                PanelEvent::Press("open-8000".into()),
            ]
        );
    }
}
