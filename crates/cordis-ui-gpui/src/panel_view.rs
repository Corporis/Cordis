//! GPUI paint of a plugin's [`Panel`], as the Mac's plugin lists draw:
//! a bar of controls, a hairline, then the rows; a quiet mark when empty.
//!
//! The view holds no state of the plugin's. The host hands it the panel
//! the plugin last returned and forwards each [`PanelEvent`] back.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, ElementId, EventEmitter, Global, IntoElement, MouseButton, Render,
    Stateful, Window, div, prelude::*, px,
};

use crate::icons::{Style, Symbols, named_symbol as named, spinner, symbol_or};
use crate::paint::{HOVER_OPACITY, MONO_FONT, SYSTEM_FONT, UI_ROW, paint, tip};
use crate::view::Ink;
use cordis_ui::ink::Tokens;
use cordis_ui::panel::{Item, Panel, PanelEvent, TextStyle};
use cordis_ui::{Chrome, Icon};

/// Drawn in the app's style ([`tokens`]): over glass its toolbar leaves the
/// backdrop showing, as the chrome's bars do.
pub struct PanelView {
    pub panel: Panel,
    pub symbols: Option<Arc<dyn Symbols>>,
}

impl EventEmitter<PanelEvent> for PanelView {}

/// A disabled control is drawn this faint, and does nothing.
const DISABLED_OPACITY: f32 = 0.4;

/// A [`Item::Dot`]'s diameter: the size of a list row's status light.
const DOT: f32 = 9.0;

/// The platform's symbols, for a panel the host did not build: a plugin's
/// own canvas reads them here, so its controls are the panels' controls.
pub struct PanelSymbols(pub Option<Arc<dyn Symbols>>);

impl Global for PanelSymbols {}

/// The app's style, resolved ([`Tokens`]): what every window, panel, menu
/// and dialog draws with. It is the one copy. The host sets it whenever the
/// theme, light or dark, the glass, the system's contrast or the person's
/// own style file changes; every view reads it as it renders and observes
/// it ([`follow_style`]), so none keeps a colour of its own to go stale.
pub struct AppTokens(pub Tokens);

impl Global for AppTokens {}

impl AppTokens {
    /// Sets the tokens, telling observers only when they changed.
    pub fn set(tokens: Tokens, cx: &mut App) {
        if cx.try_global::<Self>().map(|current| current.0) != Some(tokens) {
            cx.set_global(Self(tokens));
        }
    }
}

/// The tokens the host set; none before it did.
pub fn app_tokens(cx: &App) -> Option<Tokens> {
    cx.try_global::<AppTokens>().map(|tokens| tokens.0)
}

/// The tokens to draw with now: the host's, or with no host at all the
/// system's dark roles.
pub fn tokens(cx: &App) -> Tokens {
    app_tokens(cx).unwrap_or_else(|| Tokens::plain(true))
}

/// Repaints the view whenever the app's style changes.
pub fn follow_style<V: 'static>(cx: &mut Context<V>) {
    cx.observe_global::<AppTokens>(|_, cx| cx.notify()).detach();
}

pub fn panel_ink(window: &Window, cx: &App) -> Ink {
    panel_ink_for_appearance(window.appearance(), cx)
}

/// The ink a panel painted on its own draws with: the app's tokens as the
/// workspace's bars draw them ([`Tokens::panel`]), and only with no host
/// at all the plain roles of `appearance`.
pub fn panel_ink_for_appearance(appearance: gpui::WindowAppearance, cx: &App) -> Ink {
    app_tokens(cx)
        .map_or_else(|| Ink::for_dark(crate::is_dark(appearance)), |tokens| tokens.panel())
}

/// What the host registered as [`PanelSymbols`]; none before it did.
pub fn panel_symbols(cx: &App) -> Option<Arc<dyn Symbols>> {
    cx.try_global::<PanelSymbols>().and_then(|symbols| symbols.0.clone())
}

/// A panel's bar of controls, at the trailing edge, over its hairline.
pub fn panel_toolbar() -> gpui::Div {
    div()
        .flex_none()
        .h(px(UI_ROW + Chrome::SPACE_GROUP))
        .px(px(Chrome::SPACE_GROUP))
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(Chrome::SPACE_TIGHT))
}

/// A control's mark: the platform's symbol `name`, else `fallback`, else the
/// bundled mark of that name. Faint when disabled.
pub fn panel_mark(
    symbols: Option<&dyn Symbols>,
    name: &str,
    fallback: Option<Icon>,
    enabled: bool,
    ink: Ink,
) -> AnyElement {
    let alpha = if enabled { ink.subtle_alpha } else { ink.subtle_alpha * DISABLED_OPACITY };
    let fallback = fallback.or_else(|| Icon::named(name));
    symbol_or(symbols, name, fallback, Style::Symbol, ink.subtle, alpha)
}

/// An icon-only control, named on hover. Enabled, it washes under the
/// pointer; the caller gives it its click.
pub fn panel_button(
    id: impl Into<ElementId>,
    mark: AnyElement,
    help: &str,
    enabled: bool,
    ink: Ink,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(UI_ROW))
        .rounded(px(ink.radius.row))
        .child(mark)
        .tooltip(tip(help.to_owned(), ink))
        .when(enabled, |button| {
            button.cursor_pointer().hover(|style| style.bg(paint(ink.text, HOVER_OPACITY)))
        })
}

/// Work under way, in the place of the control that started it.
pub fn panel_busy(ink: Ink) -> AnyElement {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(UI_ROW))
        .child(spinner(ink.subtle, ink.subtle_alpha))
        .into_any_element()
}

pub(crate) fn panel_editor<V: EventEmitter<PanelEvent> + 'static>(
    id: &str,
    initial: &str,
    window: &mut Window,
    cx: &mut Context<V>,
) -> AnyElement {
    let owner = cx.weak_entity();
    let id = id.to_owned();
    let field = window.use_keyed_state(gpui::SharedString::from(id.clone()), cx, |window, cx| {
        let previous_focus = window.focused(cx);
        let field = crate::TextField::new(initial, window, cx);
        cx.subscribe_in(
            &cx.entity(),
            window,
            move |field, _, event: &crate::FieldEvent, window, cx| {
                let value = match event {
                    crate::FieldEvent::Submit(text) => Some(text.clone()),
                    crate::FieldEvent::Cancel => None,
                    crate::FieldEvent::Changed(_) => return,
                };
                if field.focus_handle().is_focused(window)
                    && let Some(handle) = &previous_focus
                {
                    window.focus(handle, cx);
                }
                _ = owner.update(cx, |_, cx| cx.emit(PanelEvent::Edited { id: id.clone(), value }));
            },
        )
        .detach();
        field
    });
    div().flex_1().min_w(px(0.0)).child(field).into_any_element()
}

impl PanelView {
    pub fn new(symbols: Option<Arc<dyn Symbols>>, cx: &mut Context<Self>) -> Self {
        follow_style(cx);
        Self { panel: Panel::default(), symbols }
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
        let ink = tokens(cx).panel();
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
                        // Once: the row it sits in would report it again.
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
            Item::Dot { color, help } => {
                let dot = div()
                    .id(gpui::ElementId::Name(key.into()))
                    .flex_none()
                    .size(px(DOT))
                    .rounded_full()
                    .bg(paint(*color, 1.0));
                match help {
                    Some(help) => dot.tooltip(tip(help.clone(), ink)).into_any_element(),
                    None => dot.into_any_element(),
                }
            }
            Item::Button { id, symbol, help, enabled } => {
                let (pressed, enabled) = (id.clone(), *enabled);
                let mark = panel_mark(symbols, symbol, None, enabled, ink);
                panel_button(
                    ElementId::Name(format!("panel-{id}").into()),
                    mark,
                    help,
                    enabled,
                    ink,
                )
                .debug_selector({
                    let id = id.clone();
                    move || format!("panel-{id}")
                })
                // A button in a pressable row is its own press, never
                // the row's as well; a disabled one's click goes nowhere.
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    if enabled {
                        cx.emit(PanelEvent::Press(pressed.clone()))
                    }
                }))
                .into_any_element()
            }
            Item::Edit { id, initial } => crate::panel_view::panel_editor(id, initial, window, cx),
            Item::Busy => panel_busy(ink),
            Item::Spacer => div().flex_1().into_any_element(),
            Item::Indent => div().flex_none().w(px(UI_ROW)).into_any_element(),
            Item::Header(text) => div()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(Chrome::DETAIL))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(paint(ink.subtle, ink.subtle_alpha))
                .child(text.clone())
                .into_any_element(),
            Item::Divider => div()
                .flex_1()
                .h(px(Chrome::HAIRLINE))
                .bg(paint(ink.separator, ink.separator_alpha))
                .into_any_element(),
        }
    }
}

impl PanelView {
    /// One row of the list. A row whose text can be pressed is pressed
    /// anywhere on it, and shows it: a wash under the pointer, a deeper one
    /// while held — as a Mac list row does. Its buttons still answer for
    /// themselves. A secondary click anywhere on it reports the same id,
    /// so the plugin can show that row's menu.
    fn row(
        &self,
        row: usize,
        items: &[Item],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ink = tokens(cx).panel();
        let cells: Vec<AnyElement> = items
            .iter()
            .enumerate()
            .map(|(at, item)| self.item(format!("row-{row}-{at}"), item, window, cx))
            .collect();
        let press = items.iter().find_map(|item| match item {
            Item::Text { press: Some(id), .. } => Some(id.clone()),
            _ => None,
        });
        let header = matches!(items.first(), Some(Item::Header(_)));
        let line = div()
            .id(("panel-row", row))
            .debug_selector(move || format!("panel-row-{row}"))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(Chrome::SPACE_INLINE))
            .min_h(px(if matches!(items, [Item::Divider]) { Chrome::HAIRLINE } else { UI_ROW }))
            .px(px(Chrome::SPACE_INLINE))
            .rounded(px(ink.radius.row))
            .when(header, |line| line.mt(px(Chrome::SPACE_SMALL)))
            .children(cells);
        match press {
            Some(id) if !header => {
                let menu = id.clone();
                line.cursor_pointer()
                    .hover(|style| style.bg(paint(ink.text, HOVER_OPACITY)))
                    .active(|style| style.bg(paint(ink.accent, Chrome::SELECTION_OPACITY * 2.0)))
                    .on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::Press(id.clone()))),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(PanelEvent::Menu(menu.clone()));
                            cx.stop_propagation();
                        }),
                    )
                    .into_any_element()
            }
            _ => line.into_any_element(),
        }
    }
}

impl Render for PanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = tokens(cx);
        let ink = style.panel();
        let panel = self.panel.clone();
        // Stays up when the list is empty, so its controls are always there.
        let bar: Vec<AnyElement> = panel
            .toolbar
            .iter()
            .enumerate()
            .map(|(at, item)| self.item(format!("bar-{at}"), item, window, cx))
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
                    .map(|(row, items)| self.row(row, items, window, cx))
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
            .when(!bar.is_empty(), |column| {
                column
                    .child(
                        panel_toolbar()
                            .bg(paint(ink.surface, if style.glass.is_some() { 0.0 } else { 1.0 }))
                            .children(bar),
                    )
                    .child(
                        div()
                            .flex_none()
                            .h(px(Chrome::HAIRLINE))
                            .bg(paint(ink.separator, ink.separator_alpha)),
                    )
            })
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
            danger: 0xFF453A,
            text_alpha: 0.85,
            subtle_alpha: 0.55,
            separator_alpha: 0.10,
            radius: cordis_ui::Radii::DEFAULT,
            contrast: None,
        }
    }

    /// A plugin painting its own panel draws in the app's tokens once the
    /// host sets them, and in the new ones when the theme changes; a
    /// contrast theme still wins.
    #[gpui::test]
    fn a_painted_panel_follows_the_app_tokens(cx: &mut TestAppContext) {
        let dark = gpui::WindowAppearance::Dark;
        cx.update(|cx| {
            assert_eq!(panel_ink_for_appearance(dark, cx), Ink::for_dark(true));
            let soft = Tokens::plain(false);
            AppTokens::set(soft, cx);
            assert_eq!(panel_ink_for_appearance(dark, cx), soft.chrome);
            let contrast = Ink { surface: 0x000000, ..ink() };
            AppTokens::set(Tokens::resolve(soft.style, Some(contrast), false), cx);
            assert_eq!(panel_ink_for_appearance(dark, cx), contrast);
        });
    }

    /// An open panel reads the app's style as it renders: a theme chosen
    /// while it is shown repaints its toolbar.
    #[gpui::test]
    fn an_open_panel_repaints_in_the_style_the_app_tokens_carry(cx: &mut TestAppContext) {
        let tokens_on =
            |surface| Tokens { chrome: Ink { surface, ..ink() }, ..Tokens::plain(true) };
        let (view, cx) = cx.add_window_view(|_, cx| {
            AppTokens::set(tokens_on(0x1E1E1E), cx);
            PanelView::new(None, cx)
        });
        cx.simulate_resize(gpui::size(px(320.), px(240.)));
        let panel = Panel {
            toolbar: vec![Item::button("refresh", "arrow.clockwise", "Refresh")],
            ..Panel::default()
        };
        cx.update(|_, cx| view.update(cx, |view, cx| view.show(panel, cx)));
        let filled = |cx: &mut gpui::VisualTestContext, surface: u32| {
            cx.run_until_parked();
            cx.update(|window, _| {
                let at = gpui::point(px(300.), px(4.)).scale(window.scale_factor());
                window.painted_quads().iter().any(|quad| {
                    quad.background.as_solid() == Some(paint(surface, 1.0).into())
                        && quad.bounds.contains(&at)
                })
            })
        };
        assert!(filled(cx, 0x1E1E1E));
        cx.update(|_, cx| AppTokens::set(tokens_on(0xF7F8FA), cx));
        assert!(filled(cx, 0xF7F8FA) && !filled(cx, 0x1E1E1E));
    }

    #[gpui::test]
    fn an_inline_edit_keeps_typing_across_panel_updates(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| PanelView::new(None, cx));
        let mut panel = Panel::default();
        panel.rows.push(vec![Item::Edit { id: "name".into(), initial: "old".into() }]);
        let seen = Rc::new(RefCell::new(Vec::new()));
        cx.update(|_, cx| {
            let sink = seen.clone();
            cx.subscribe(&view, move |_, event: &PanelEvent, _| {
                sink.borrow_mut().push(event.clone())
            })
            .detach();
            view.update(cx, |view, cx| view.show(panel.clone(), cx));
        });
        cx.run_until_parked();
        cx.simulate_input("work");
        panel.toolbar.push(Item::Busy);
        cx.update(|_, cx| view.update(cx, |view, cx| view.show(panel, cx)));
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        assert_eq!(
            *seen.borrow(),
            [PanelEvent::Edited { id: "name".into(), value: Some("work".into()) }]
        );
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
            let mut view = PanelView::new(None, cx);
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
        // A secondary click anywhere on the row asks for that row's menu.
        let spacer = gpui::point(px(140.0), px(UI_ROW + 20.0));
        cx.simulate_mouse_down(spacer, gpui::MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            *seen.borrow(),
            [
                PanelEvent::Press("refresh".into()),
                PanelEvent::Press("close-8000".into()),
                PanelEvent::Press("open-8000".into()),
                PanelEvent::Menu("open-8000".into()),
            ]
        );
    }

    #[gpui::test]
    fn a_row_is_pressed_anywhere_once_and_a_header_not_at_all(cx: &mut TestAppContext) {
        let pressable = |id: &str| Item::Text {
            text: id.into(),
            style: TextStyle::Body,
            press: Some(id.into()),
            help: None,
        };
        let panel = Panel {
            toolbar: Vec::new(),
            rows: vec![
                vec![
                    Item::Header("tmux sessions".into()),
                    Item::Spacer,
                    Item::button("new", "plus", "New"),
                ],
                vec![pressable("work"), Item::Spacer, Item::button("end-work", "xmark", "End")],
                vec![Item::Divider],
            ],
            empty: None,
        };
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut view = PanelView::new(None, cx);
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
        let header = cx.debug_bounds("panel-row-0").expect("header row");
        cx.simulate_click(
            gpui::point(header.origin.x + px(40.0), header.center().y),
            Modifiers::default(),
        );
        let row = cx.debug_bounds("panel-row-1").expect("session row");
        // The empty middle of the row, the text, then its End button.
        cx.simulate_click(row.center(), Modifiers::default());
        cx.simulate_click(
            gpui::point(row.origin.x + px(12.0), row.center().y),
            Modifiers::default(),
        );
        let end = cx.debug_bounds("panel-end-work").expect("end button");
        cx.simulate_click(end.center(), Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            *seen.borrow(),
            [
                PanelEvent::Press("work".into()),
                PanelEvent::Press("work".into()),
                PanelEvent::Press("end-work".into()),
            ]
        );
    }
}
