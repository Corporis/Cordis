//! A phone's inset grouped list, as UIKit draws one: the one look every
//! list on a phone has — the host list, a plugin's panel, Files. A section
//! is a quiet header over a rounded card of rows; a row is a tile, a title
//! over a detail, and what can be done with it at its trailing edge; a
//! separator starts where the text does. Controls that act on the whole
//! screen float at its foot in a glass capsule, as the host list's search
//! and Add do.
//!
//! Only metrics ([`Touch`]) and colours ([`ListInk`]) are named here, so a
//! list drawn with these parts cannot drift from the others.

use cordis_ui::phone::Touch;
use cordis_ui::{Chrome, Icon};
use gpui::{
    AnyElement, App, Bounds, ElementId, FontWeight, Global, LongPressEvent, Pixels, SharedString,
    Stateful, TouchPhase, Window, canvas, div, prelude::*, px,
};

use crate::icons::{Style, Symbols, symbol_or};
use crate::paint::{MONO_FONT, paint};
use crate::view::{Ink, PhoneColors};

/// Where a row's words start when it has a tile: what its separator is
/// inset by, as UIKit insets it.
pub const TEXT_INSET: f32 = Touch::MARGIN + Touch::HOST_TILE + Touch::ROW_GAP;

/// The colours of a phone's lists: the chrome's roles, and the surfaces
/// UIKit names that the roles do not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListInk {
    pub text: (u32, f32),
    pub subtle: (u32, f32),
    /// `tertiaryLabel`: a disclosure chevron.
    pub tertiary: (u32, f32),
    pub accent: u32,
    pub presence: u32,
    pub warning: u32,
    pub danger: u32,
    pub separator: (u32, f32),
    /// The card's fill (`secondarySystemGroupedBackground`).
    pub cell: u32,
    /// A row held down.
    pub pressed: u32,
    pub dark: bool,
}

impl ListInk {
    /// `ink`'s roles over a phone's surfaces.
    pub fn new(ink: Ink, colors: PhoneColors) -> Self {
        Self {
            text: (ink.text, ink.text_alpha),
            subtle: (ink.subtle, ink.subtle_alpha),
            tertiary: colors.tertiary,
            accent: ink.accent,
            presence: ink.presence,
            warning: ink.warning,
            danger: ink.danger,
            separator: (ink.separator, ink.separator_alpha * Touch::SEPARATOR_STRENGTH),
            cell: colors.cell,
            pressed: colors.pressed,
            dark: ink.is_dark(),
        }
    }

    /// A mark's colour in `tone`.
    pub fn tone(&self, tone: cordis_ui::Tone) -> (u32, f32) {
        match tone {
            cordis_ui::Tone::Secondary => self.subtle,
            cordis_ui::Tone::Success => (self.presence, 1.0),
            cordis_ui::Tone::Warning => (self.warning, 1.0),
            cordis_ui::Tone::Danger => (self.danger, 1.0),
        }
    }

    /// A plugin view's: the app's chrome over the phone's surfaces as the
    /// host last set them ([`ListPhone`]).
    pub fn of(cx: &App) -> Self {
        let phone = list_phone(cx).unwrap_or_default();
        Self::new(crate::tokens(cx).chrome, phone.colors)
    }
}

/// What the host knows of the phone that the app's tokens do not: its
/// surfaces in the system's colours, and how much of the screen's foot the
/// home indicator takes. Set, plugin views draw as a phone's lists; unset,
/// an iPhone build still does, with UIKit's light values.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ListPhone {
    pub colors: PhoneColors,
    pub bottom: f32,
}

impl Global for ListPhone {}

impl ListPhone {
    /// Sets it, telling observers only when it changed.
    pub fn set(self, cx: &mut App) {
        if cx.try_global::<Self>() != Some(&self) {
            cx.set_global(self);
        }
    }
}

/// The phone plugin views draw for, if they draw for one ([`ListPhone`]).
pub fn list_phone(cx: &App) -> Option<ListPhone> {
    cx.try_global::<ListPhone>().copied().or_else(|| {
        cfg!(target_os = "ios")
            .then(|| ListPhone { bottom: Touch::HOME_INDICATOR, ..ListPhone::default() })
    })
}

/// A section: its header, if it has one, over its card.
pub fn section(header: Option<gpui::Div>, card: Option<gpui::Div>) -> gpui::Div {
    div().flex_none().flex().flex_col().mt(px(Touch::SECTION_GAP)).children(header).children(card)
}

/// A section's name, quiet over its card, with what acts on the whole
/// section at its trailing edge.
pub fn header(name: impl Into<SharedString>, trailing: Vec<AnyElement>, ink: ListInk) -> gpui::Div {
    let controls = !trailing.is_empty();
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_SMALL))
        .pl(px(Touch::MARGIN))
        .when(controls, |header| header.h(px(Touch::TARGET)).mb(px(Chrome::SPACE_SMALL)))
        .when(!controls, |header| header.mb(px(Touch::SECTION_HEADER_GAP)))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(Touch::SECTION_HEADER))
                .text_color(paint(ink.subtle.0, ink.subtle.1))
                .child(name.into()),
        )
        .children(trailing)
}

/// The rounded card a section's rows sit in.
pub fn card(rows: Vec<AnyElement>, ink: ListInk) -> gpui::Div {
    div()
        .flex_none()
        .rounded(px(Touch::CARD_RADIUS))
        .overflow_hidden()
        .bg(paint(ink.cell, 1.0))
        .flex()
        .flex_col()
        .children(rows)
}

/// One row's frame: its height, the margins, and its parts in a line. It is
/// placed in its card by the caller, and given its separator.
pub fn row(id: impl Into<ElementId>, two_lines: bool) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .relative()
        .flex_none()
        .h(px(if two_lines { Touch::HOST_ROW } else { Touch::ROW }))
        .px(px(Touch::MARGIN))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Touch::ROW_GAP))
}

/// The line over a row that is not its card's first, from `inset` to the
/// card's edge.
pub fn separator(inset: f32, ink: ListInk) -> gpui::Div {
    div()
        .absolute()
        .top(px(0.0))
        .left(px(inset))
        .right(px(0.0))
        .h(px(Touch::SEPARATOR))
        .bg(paint(ink.separator.0, ink.separator.1))
}

/// A row's leading mark, in a tile's width.
pub fn tile(mark: AnyElement) -> gpui::Div {
    div().flex_none().w(px(Touch::HOST_TILE)).flex().items_center().justify_center().child(mark)
}

/// A row's title over its detail.
pub fn words(
    title: impl Into<SharedString>,
    mono: bool,
    detail: Option<SharedString>,
    ink: ListInk,
) -> gpui::Div {
    div()
        .flex_1()
        .min_w(px(0.0))
        .flex()
        .flex_col()
        .gap(px(Chrome::HAIRLINE))
        .child(
            div()
                .truncate()
                .text_size(px(Touch::BODY))
                .font_weight(FontWeight::MEDIUM)
                .text_color(paint(ink.text.0, ink.text.1))
                .when(mono, |title| title.font_family(MONO_FONT))
                .child(title.into()),
        )
        .children(detail.map(|detail| {
            div()
                .truncate()
                .text_size(px(Touch::DETAIL))
                .text_color(paint(ink.subtle.0, ink.subtle.1))
                .child(detail)
        }))
}

/// A row's or a header's control: a finger's target around its mark.
pub fn button(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    mark: AnyElement,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(name.into())
        .flex_none()
        .size(px(Touch::TARGET))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .active(|style| style.opacity(Touch::DIMMED))
        .child(mark)
}

/// The platform's symbol `name`, else `fallback`, else the bundled mark of
/// that name, at `style`'s size.
pub fn mark(
    symbols: Option<&dyn Symbols>,
    name: &str,
    fallback: Option<Icon>,
    style: Style,
    (rgb, alpha): (u32, f32),
) -> AnyElement {
    let fallback = fallback.or_else(|| Icon::named(name));
    symbol_or(symbols, name, fallback, style, rgb, alpha)
}

/// Laid over a row: pressed and held, it calls `on`, and the press is not
/// a tap.
pub fn held(on: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    let on = std::rc::Rc::new(on);
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
            let on = on.clone();
            window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
                if phase.bubble()
                    && event.phase == TouchPhase::Started
                    && bounds.contains(&event.start_position)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    on(window, cx);
                }
            });
        },
    )
    .absolute()
    .size_full()
}

/// The glass capsule at the screen's foot that holds the controls acting on
/// the whole screen, as the host list's search does; `bottom` is what the
/// home indicator takes.
pub fn dock(controls: Vec<AnyElement>, bottom: f32, ink: ListInk) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .justify_center()
        .pt(px(Chrome::SPACE_SMALL))
        .pb(px(bottom + Touch::DOCK_MARGIN))
        .child(
            div()
                .debug_selector(|| "phone-dock".into())
                .h(px(Touch::SEARCH))
                .px(px((Touch::SEARCH - Touch::TARGET) / 2.0))
                .rounded(px(Touch::SEARCH_RADIUS))
                .bg(paint(ink.cell, 0.83))
                .shadow_md()
                .border_1()
                .border_color(gpui::white().opacity(if ink.dark { 0.2 } else { 0.85 }))
                .flex()
                .flex_row()
                .items_center()
                .children(controls),
        )
}
