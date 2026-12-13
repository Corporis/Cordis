//! The keys a software keyboard does not have (`KeyBar`), in one row over
//! it: Escape, the Control and Option latches, Tab and Shift-Tab, the
//! arrows, the symbols a keyboard keeps a page away, and the keyboard's own
//! show-or-hide, which stays put while the rest scrolls on a narrow phone.
//! A latch lights while it is armed, so the next key is seen to carry it.

use cordis_ui::Rect;
use cordis_ui::phone::{BarKey, Phone, Touch, arrow_steps, bar_keys};
use gpui::{ClickEvent, Context, FontWeight, IntoElement, div, prelude::*, px};

use super::{ChromeEvent, ChromeView, glyph_in};
use crate::icons::Style;
use crate::paint::{at, paint};

pub(super) fn bar(
    view: &ChromeView,
    rect: Rect,
    phone: Phone,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let ink = view.ink(cx);
    let order = if view.phone.key_order.is_empty() {
        cordis_ui::phone::bar_order(&[])
    } else {
        view.phone.key_order.clone()
    };
    let laid = bar_keys(rect, phone.insets, &order);
    let strip = laid.strip;
    // Inside the strip, which scrolls: places from its leading edge.
    let keys: Vec<gpui::AnyElement> = laid
        .keys
        .iter()
        .map(|(key, place)| {
            let place = Rect { x: place.x - strip.x, y: place.y - rect.y, ..*place };
            key_button(view, *key, place, cx).into_any_element()
        })
        .collect();
    let row =
        div().relative().flex_none().w(px(laid.row_width())).h(px(strip.height)).children(keys);
    let keyboard = Rect { y: laid.keyboard.y - rect.y, ..laid.keyboard };
    // The strip and fixed keyboard control share a single floating surface.
    at(rect)
        .bg(paint(ink.surface, 1.0))
        .child(
            div()
                .absolute()
                .left(px(strip.x))
                .right(px(phone.insets.right + Touch::KEY_INSET))
                .top(px(4.0))
                .h(px(Touch::KEY_BAR - 8.0))
                .rounded_full()
                .bg(paint(view.phone.colors.menu, 0.88))
                .border_1()
                .border_color(paint(ink.text, 0.25))
                .shadow_sm(),
        )
        .child(
            div()
                .id("phone-key-strip")
                .absolute()
                .left(px(strip.x))
                .top_0()
                .w(px(strip.width))
                .h(px(strip.height))
                .overflow_x_scroll()
                .child(row),
        )
        .child(key_button(view, BarKey::Keyboard, keyboard, cx))
}

fn key_button(
    view: &ChromeView,
    key: BarKey,
    place: Rect,
    cx: &mut Context<ChromeView>,
) -> gpui::Stateful<gpui::Div> {
    let ink = view.ink(cx);
    let held = match key {
        BarKey::Control => view.phone.held.control,
        BarKey::Option => view.phone.held.option,
        _ => false,
    };
    let colors = view.phone.colors;
    // A gray button's face, or the tint while a latch is armed.
    let (fill, label) =
        if held { (paint(ink.accent, 1.0), 0xFFFFFF) } else { (paint(0, 0.0), ink.text) };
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
        .debug_selector(move || format!("phone-key-{}", key.name()))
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
        .when(key.is_arrow(), |button| button.child(arrow_drag(key, cx.entity())))
}

/// Claims a finger that lands on an arrow key, so a drag from it moves the
/// cursor an arrow per [`cordis_ui::phone::ARROW_TRAVEL`] rather than
/// scrolling the row. Let go without travelling, it was a tap: that arrow.
fn arrow_drag(key: BarKey, view: gpui::Entity<ChromeView>) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let view = view.downgrade();
            window.on_mouse_event(move |event: &gpui::TouchDragEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                let point = (f32::from(event.position.x), f32::from(event.position.y));
                let _ = view.update(cx, |view, cx| match event.phase {
                    gpui::TouchPhase::Started => {
                        if bounds.contains(&event.start_position) && !window.default_prevented() {
                            window.prevent_default();
                            view.phone.arrow_drag = Some((key, point, false));
                        }
                    }
                    gpui::TouchPhase::Moved => {
                        let Some((from, origin, _)) = view.phone.arrow_drag else { return };
                        if from != key {
                            return;
                        }
                        let (keys, next) = arrow_steps(origin, point);
                        let sent = !keys.is_empty();
                        for arrow in keys {
                            view.send(ChromeEvent::Key(arrow), cx);
                        }
                        if let Some(drag) = &mut view.phone.arrow_drag {
                            drag.1 = next;
                            drag.2 |= sent;
                        }
                    }
                    gpui::TouchPhase::Ended => {
                        if let Some((from, _, sent)) = view.phone.arrow_drag
                            && from == key
                        {
                            view.phone.arrow_drag = None;
                            if !sent {
                                view.send(ChromeEvent::Key(key), cx);
                            }
                        }
                    }
                    gpui::TouchPhase::Cancelled => view.phone.arrow_drag = None,
                });
            });
        },
    )
    .absolute()
    .size_full()
}

/// What an arrow key shows where no symbol is drawn.
fn arrow(key: BarKey) -> &'static str {
    match key {
        BarKey::Tab => "⇥",
        BarKey::Left => "←",
        BarKey::Down => "↓",
        BarKey::Up => "↑",
        BarKey::Right => "→",
        _ => "",
    }
}
