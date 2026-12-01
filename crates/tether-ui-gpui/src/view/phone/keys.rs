//! The keys a software keyboard does not have (`KeyBar`), in one row over
//! it: Escape, the Control and Option latches, Tab, the arrows, and the
//! keyboard's own show-or-hide. A latch lights while it is armed, so the
//! next key is seen to carry it.

use gpui::{ClickEvent, Context, FontWeight, IntoElement, div, prelude::*, px};
use tether_ui::Rect;
use tether_ui::phone::{BarKey, Phone, Touch, bar_keys};

use super::{ChromeEvent, ChromeView, glyph_in};
use crate::icons::Style;
use crate::paint::{at, hairline, paint};

pub(super) fn bar(
    view: &ChromeView,
    rect: Rect,
    phone: Phone,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let ink = view.ink;
    let keys: Vec<gpui::AnyElement> = bar_keys(rect, phone.insets)
        .into_iter()
        .map(|(key, place)| {
            let place = Rect { y: place.y - rect.y, ..place };
            key_button(view, key, place, cx).into_any_element()
        })
        .collect();
    // The keyboard's own backdrop, as an input view styled `.keyboard` is.
    at(rect)
        .bg(paint(view.phone.colors.keys, 1.0))
        .child(hairline(rect.width, true, paint(ink.separator, ink.separator_alpha)))
        .children(keys)
}

fn key_button(
    view: &ChromeView,
    key: BarKey,
    place: Rect,
    cx: &mut Context<ChromeView>,
) -> gpui::Stateful<gpui::Div> {
    let ink = view.ink;
    let held = match key {
        BarKey::Control => view.phone.held.control,
        BarKey::Option => view.phone.held.option,
        _ => false,
    };
    let colors = view.phone.colors;
    // A gray button's face, or the tint while a latch is armed.
    let (fill, label) =
        if held { (paint(ink.accent, 1.0), 0xFFFFFF) } else { (paint(colors.key, 1.0), ink.text) };
    let face = match key.symbol() {
        Some(_) if key == BarKey::Keyboard => {
            let name = if view.phone().is_some_and(|phone| phone.keyboard) {
                "keyboard.chevron.compact.down"
            } else {
                "keyboard"
            };
            glyph_in(view, name, None, "⌨", Style::Key, label, 1.0)
        }
        Some(name) => glyph_in(view, name, None, arrow(key), Style::Key, label, 1.0),
        None => div()
            .text_size(px(Touch::KEY_TEXT))
            .font_weight(FontWeight::MEDIUM)
            .text_color(paint(label, 1.0))
            .child(key.label())
            .into_any_element(),
    };
    div()
        .id(("phone-key", key as usize))
        .role(gpui::Role::Button)
        .aria_label(key.label())
        .absolute()
        .left(px(place.x))
        .top(px(place.y))
        .w(px(place.width))
        .h(px(place.height))
        .rounded(px(Touch::KEY_RADIUS))
        .bg(fill)
        .flex()
        .items_center()
        .justify_center()
        .active(move |style| style.bg(paint(colors.pressed, 1.0)))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.send(ChromeEvent::Key(key), cx);
        }))
        .child(face)
}

/// What an arrow key shows where no symbol is drawn.
fn arrow(key: BarKey) -> &'static str {
    match key {
        BarKey::Left => "←",
        BarKey::Down => "↓",
        BarKey::Up => "↑",
        BarKey::Right => "→",
        _ => "",
    }
}
