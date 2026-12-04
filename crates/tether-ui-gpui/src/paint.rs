//! Paint pieces the chrome, the panels and Settings share.

use gpui::{
    App, ClickEvent, Context, FontWeight, IntoElement, Render, Role, SharedString, Stateful,
    Window, div, prelude::*, px, rgb,
};

use crate::icons::{Icon, Style, icon};
use crate::menu::{MenuText, menu_fill, menu_surface, menu_text};
use crate::view::{ChromeEvent, ChromeView, Ink};
use tether_ui::{Chrome, Rect};

pub(crate) fn rule(horizontal: bool, ink: Ink) -> gpui::Div {
    let accent = rgb(ink.accent);
    if horizontal {
        div().absolute().bottom(px(0.0)).left(px(0.0)).right(px(0.0)).h(px(Chrome::RULE)).bg(accent)
    } else {
        div().absolute().top(px(0.0)).bottom(px(0.0)).left(px(0.0)).w(px(Chrome::RULE)).bg(accent)
    }
}

/// A name on hover (`.help`): the chrome says nothing until asked. Drawn as
/// a menu is ([`crate::menu`]): the same frame, fill, padding and type, so a
/// tooltip, a menu and a notice read as one family. Opaque even over glass:
/// it floats over whatever text is under the pointer.
struct Tip {
    text: SharedString,
    ink: Ink,
}

/// A tooltip wraps rather than running across the window, and stops here.
const TIP_WIDTH: f32 = 320.0;
const TIP_LINES: usize = 4;

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        tip_card(self.ink, &self.text)
    }
}

/// A tooltip's card, for a host that places one itself: what a hovered
/// terminal link says it does.
pub fn tip_card(ink: Ink, text: &str) -> gpui::Div {
    menu_surface(ink, menu_fill(ink, false, 1.0))
        .font_family(SYSTEM_FONT)
        .max_w(px(TIP_WIDTH))
        .px(px(Chrome::SPACE_GROUP))
        .py(px(Chrome::SPACE_SMALL))
        .child(
            menu_text(ink, text, MenuText::Detail, TIP_LINES)
                .text_color(paint(ink.text, ink.text_alpha)),
        )
}

/// A control's name, shown on hover.
pub fn tip(
    text: impl Into<SharedString>,
    ink: Ink,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip { text: text.clone(), ink }).into()
}

/// An icon button on the status bar. It sends `event`; the host acts.
pub(crate) fn control(
    view: &ChromeView,
    id: &'static str,
    symbol: Icon,
    selected: bool,
    event: ChromeEvent,
    height: f32,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.ink;
    hit(
        id,
        id,
        selected,
        ink,
        cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.send(event.clone(), cx);
        }),
    )
    .aria_label("Settings")
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .w(px(Chrome::ICON))
    .h(px(height))
    .child(icon(view.symbols.as_deref(), symbol, Style::Symbol, ink.subtle, ink.subtle_alpha))
}

/// A chrome control. Selected uses the accent wash. Otherwise the pointer
/// washes the label colour, matching `ChromeButtonStyle`.
pub(crate) fn hit(
    id: impl Into<gpui::ElementId>,
    selector: &'static str,
    selected: bool,
    ink: Ink,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    let mut el = div()
        .id(id)
        .role(Role::Button)
        .debug_selector(move || selector.to_owned())
        .on_click(click)
        .rounded(px(Chrome::ROW_RADIUS));
    if selected {
        el = el.bg(rgb(ink.accent).opacity(Chrome::SELECTION_OPACITY));
    } else {
        el = el.hover(|style| style.bg(rgb(ink.text).opacity(HOVER_OPACITY)));
    }
    el
}

/// Empty titlebar, to the right of the chips. The window moves from here;
/// the view hears the press.
pub(crate) fn drag_strip(height: f32) -> Stateful<gpui::Div> {
    div().id("titlebar-drag").debug_selector(|| "titlebar-drag".to_owned()).h(px(height)).flex_1()
}

pub(crate) fn named(ink: &Ink, text: &str, size: f32, medium: bool, bright: bool) -> gpui::Div {
    let mut label = div()
        .flex_none()
        .text_size(px(size))
        .line_height(px(if size >= Chrome::TITLE { TITLE_LINE } else { DETAIL_LINE }))
        .text_color(paint(ink.text, if bright { ink.text_alpha } else { ink.subtle_alpha }))
        .child(text.to_owned());
    if medium {
        label = label.font_weight(FontWeight::MEDIUM);
    }
    label
}

pub(crate) fn at(rect: Rect) -> gpui::Div {
    div().absolute().left(px(rect.x)).top(px(rect.y)).w(px(rect.width)).h(px(rect.height))
}

pub(crate) fn bar(y: f32, width: f32, height: f32) -> gpui::Div {
    div().absolute().left(px(0.0)).top(px(y)).w(px(width)).h(px(height))
}

pub(crate) fn hairline(width: f32, top: bool, color: gpui::Rgba) -> gpui::Div {
    let mut line = div().absolute().left(px(0.0)).w(px(width)).h(px(Chrome::HAIRLINE)).bg(color);
    line = if top { line.top(px(0.0)) } else { line.bottom(px(0.0)) };
    line
}

pub(crate) fn paint(color: u32, alpha: f32) -> gpui::Rgba {
    rgb(color).opacity(alpha)
}

pub(crate) const TITLE_LINE: f32 = 16.0;
pub(crate) const DETAIL_LINE: f32 = 14.0;
/// How much a hovered control is washed.
pub(crate) const HOVER_OPACITY: f32 = 0.06;
/// A row's height on a Mac.
pub(crate) const UI_ROW: f32 = 22.0;
/// GPUI's portable name for the platform UI font: SF on a Mac, Segoe on Windows.
pub(crate) const SYSTEM_FONT: &str = ".SystemUIFont";
/// A monospaced face: a port, a path, a fingerprint. The system's own
/// (`.monospaced()`) is not reachable by family name, and `SF Mono` is
/// Terminal's private copy; Menlo ships with every Mac.
pub(crate) const MONO_FONT: &str = "Menlo";
