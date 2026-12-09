//! A phone's pull-down menus, as UIKit draws a bar button's menu: a rounded
//! card by the button, rows a finger tall with their mark at the trailing
//! edge, sections set apart by a thicker band and headed by their name,
//! the destructive verb in red. A press anywhere else closes it and does
//! nothing more.

use cordis_ui::phone::{Phone, Touch};
use cordis_ui::{Chrome, Icon, Rect};
use gpui::{
    Animation, AnimationExt, ClickEvent, Context, IntoElement, MouseButton, MouseDownEvent, div,
    prelude::*, px,
};

use super::{ChromeEvent, ChromeView, Menu, PhoneCommand, glyph_in};
use crate::icons::Style;
use crate::paint::paint;
use crate::view::HostAction;

/// One section: a header, when it has one, and its rows.
type Section = (Option<String>, Vec<gpui::AnyElement>);

/// The open menu, over a clear layer that closes it.
pub(super) fn over(
    view: &ChromeView,
    menu: Menu,
    bar: Rect,
    phone: Phone,
    cx: &mut Context<ChromeView>,
) -> gpui::Div {
    let width = view.workspace.width;
    let card_width = Touch::MENU_WIDTH.min(width - Touch::MARGIN * 2.0);
    let (left, top) = match menu {
        Menu::Title => ((width - card_width) / 2.0, bar.y + bar.height + 6.0),
        Menu::Commands => (
            width - phone.insets.right - Touch::MARGIN / 2.0 - card_width,
            bar.y + bar.height + 6.0,
        ),
        Menu::Host(_, row) => (phone.insets.left + Touch::MARGIN, row + Touch::HOST_ROW + 8.0),
        Menu::Terminal(y) => {
            // Under the finger, or over it where there is no room below.
            let rows: usize = view.phone.terminal_menu.iter().map(Vec::len).sum();
            let sections = view.phone.terminal_menu.len().saturating_sub(1);
            let height = rows as f32 * Touch::MENU_ROW + sections as f32 * Touch::MENU_SECTION_GAP;
            let floor = view.workspace.height - phone.insets.bottom - 8.0;
            let top = if y + 24.0 + height <= floor {
                y + 24.0
            } else {
                (y - 24.0 - height).max(bar.y + bar.height + 6.0)
            };
            ((width - card_width) / 2.0, top)
        }
    };
    let sections = match menu {
        Menu::Title => title_sections(view, cx),
        Menu::Commands => command_sections(view, cx),
        Menu::Host(index, _) => host_sections(view, index, cx),
        Menu::Terminal(_) => terminal_sections(view, cx),
    };
    let ink = view.ink(cx);
    // Longer than the room it has, it scrolls, as a context menu does.
    let mut card = div().id("phone-menu").min_h(px(0.0)).overflow_y_scroll().flex().flex_col();
    for (index, (header, rows)) in sections.into_iter().enumerate() {
        if index > 0 {
            card = card.child(
                div()
                    .flex_none()
                    .h(px(Touch::MENU_SECTION_GAP))
                    .bg(paint(ink.separator, ink.separator_alpha)),
            );
        }
        let header = header.map(|header| {
            div()
                .flex_none()
                .px(px(Touch::MARGIN))
                .pt(px(Chrome::SPACE_GROUP))
                .pb(px(Chrome::SPACE_SMALL))
                .truncate()
                .text_size(px(Touch::CAPTION))
                .text_color(paint(ink.subtle, ink.subtle_alpha))
                .child(header)
        });
        card = card.children(header);
        for (at, row) in rows.into_iter().enumerate() {
            if at > 0 {
                card = card.child(
                    div()
                        .flex_none()
                        .h(px(Touch::SEPARATOR))
                        .bg(paint(ink.separator, ink.separator_alpha)),
                );
            }
            card = card.child(row);
        }
    }
    // Pressed and held, the row lifts over the list, which dims under it.
    let lifted = match menu {
        Menu::Host(index, row) => Some(
            super::hosts::lifted(view, index, cx)
                .absolute()
                .left(px(phone.insets.left + Touch::MARGIN))
                .right(px(phone.insets.right + Touch::MARGIN))
                .top(px(row)),
        ),
        _ => None,
    };
    let mut layer = div().absolute().size_full();
    if lifted.is_some() {
        layer = layer.bg(paint(cordis_ui::ink::system::BLACK, Touch::SCRIM));
    }
    let room = (view.workspace.height - top - phone.insets.bottom - 8.0).max(Touch::MENU_ROW);
    // Opened, it grows out of what opened it and comes up, as a menu does.
    let opening = gpui::SharedString::from(format!("phone-menu-open-{menu:?}"));
    layer
        .children(lifted)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.phone.menu = None;
                cx.notify();
            }),
        )
        .child(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(card_width))
                .rounded(px(Touch::MENU_RADIUS))
                .overflow_hidden()
                .bg(paint(view.phone.colors.menu, 1.0))
                .shadow_lg()
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(measure(cx.entity()))
                .child(card)
                .map(|card| {
                    if !view.phone.motion {
                        return card.max_h(px(room)).into_any_element();
                    }
                    card.with_animation(
                        opening,
                        Animation::new(OPEN).with_easing(gpui::ease_out_quint()),
                        move |card, delta| {
                            card.opacity(delta).max_h(px(room * (0.3 + 0.7 * delta)))
                        },
                    )
                    .into_any_element()
                }),
        )
}

/// How long a menu takes to open.
const OPEN: std::time::Duration = std::time::Duration::from_millis(280);

/// Keeps where the card was laid out, for the host to leave the terminal's
/// surface a hole there; a change is drawn again with the hole.
fn measure(view: gpui::Entity<ChromeView>) -> impl IntoElement {
    gpui::canvas(
        move |bounds, window, cx| {
            let changed =
                view.update(cx, |view, _| view.phone.card.replace(bounds) != Some(bounds));
            if changed {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// Every terminal open, by host, the one in front checked, then a new one.
fn title_sections(view: &ChromeView, cx: &mut Context<ChromeView>) -> Vec<Section> {
    let ink = view.ink(cx);
    let mut sections: Vec<Section> = view
        .phone
        .groups
        .iter()
        .enumerate()
        .map(|(group_at, group)| {
            let rows = group
                .terminals
                .iter()
                .enumerate()
                .map(|(at, choice)| {
                    let check = choice.current.then(|| {
                        glyph_in(
                            view,
                            "checkmark",
                            Some(Icon::Check),
                            "✓",
                            Style::Caption,
                            ink.text,
                            ink.text_alpha,
                        )
                    });
                    let (key, current) = (choice.key, choice.current);
                    let id = format!("phone-terminal-{group_at}-{at}");
                    row(id, &choice.title, ink.text, cx, move |this, cx| {
                        if current {
                            this.phone.menu = None;
                            cx.notify();
                        } else {
                            this.choose(ChromeEvent::ShowTerminal(key), cx);
                        }
                    })
                    .children(check)
                    .into_any_element()
                })
                .collect();
            (Some(group.host.clone()), rows)
        })
        .collect();
    if let Some(command) = view.phone.new_terminal.clone() {
        let plus =
            glyph_in(view, "plus", Some(Icon::Plus), "+", Style::Caption, ink.text, ink.text_alpha);
        sections.push((None, vec![command_row(view, &command, Some(plus), cx)]));
    }
    sections
}

/// The ⋯ menu: the plugins the bar has no room for, under their names,
/// then what the host gave, in its sections.
fn command_sections(view: &ChromeView, cx: &mut Context<ChromeView>) -> Vec<Section> {
    let ink = view.ink(cx);
    let plugins: Vec<gpui::AnyElement> = view
        .accessories
        .iter()
        .enumerate()
        .filter(|(_, button)| !button.status_meter && !button.hidden && !button.shell)
        .map(|(index, button)| {
            let mark =
                glyph_in(view, &button.symbol, None, "", Style::Caption, ink.text, ink.text_alpha);
            row(
                format!("phone-plugin-{index}"),
                &capitalised(&button.name),
                ink.text,
                cx,
                move |this, cx| {
                    this.choose(ChromeEvent::Accessory(index), cx);
                },
            )
            .child(mark)
            .into_any_element()
        })
        .collect();
    let commands = view.phone.commands.iter().map(|section| {
        let rows = section
            .iter()
            .map(|command| {
                let mark = command.destructive.then(|| {
                    glyph_in(view, "xmark", Some(Icon::Close), "✕", Style::Caption, ink.danger, 1.0)
                });
                command_row(view, command, mark, cx)
            })
            .collect();
        (None, rows)
    });
    (!plugins.is_empty()).then_some((None, plugins)).into_iter().chain(commands).collect()
}

/// A host pressed and held: connect, its identity, edit it, delete it —
/// one list, the destructive verb last and red, as `.contextMenu` draws it.
fn host_sections(view: &ChromeView, index: usize, cx: &mut Context<ChromeView>) -> Vec<Section> {
    let ink = view.ink(cx);
    let items = [
        (HostAction::Connect, "Connect", ink.text),
        (HostAction::Identity, "Identity and Authentication…", ink.text),
        (HostAction::Edit, "Edit…", ink.text),
        (HostAction::Delete, "Delete Host…", ink.danger),
    ];
    let rows = items
        .into_iter()
        .map(|(action, title, color)| {
            let id = format!("phone-host-{index}-{action:?}");
            row(id, title, color, cx, move |this, cx| {
                this.choose(ChromeEvent::HostAction(index, action), cx);
            })
            .into_any_element()
        })
        .collect();
    vec![(None, rows)]
}

/// The terminal pressed and held: select, copy, paste, then its own menu.
fn terminal_sections(view: &ChromeView, cx: &mut Context<ChromeView>) -> Vec<Section> {
    let ink = view.ink(cx);
    view.phone
        .terminal_menu
        .iter()
        .enumerate()
        .map(|(at, section)| {
            let rows = section
                .iter()
                .enumerate()
                .map(|(row_at, item)| {
                    let color = if item.destructive { ink.danger } else { ink.text };
                    let mark = if item.checked {
                        Some(glyph_in(
                            view,
                            "checkmark",
                            Some(Icon::Check),
                            "✓",
                            Style::Caption,
                            color,
                            1.0,
                        ))
                    } else {
                        item.symbol.as_deref().map(|symbol| {
                            glyph_in(view, symbol, None, "", Style::Caption, color, 1.0)
                        })
                    };
                    let (pick, enabled) = (item.pick, item.enabled);
                    let id = format!("phone-terminal-menu-{at}-{row_at}");
                    let row = row(id, &item.title, color, cx, move |this, cx| {
                        if enabled {
                            this.choose(ChromeEvent::TerminalMenu(pick), cx);
                        }
                    })
                    .children(mark);
                    if enabled {
                        row.into_any_element()
                    } else {
                        row.opacity(Touch::DIMMED).into_any_element()
                    }
                })
                .collect();
            (None, rows)
        })
        .collect()
}

/// A plugin's name as a menu item's title, each word capitalised.
fn capitalised(name: &str) -> String {
    name.split(' ')
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        })
        .collect::<Vec<String>>()
        .join(" ")
}

fn command_row(
    view: &ChromeView,
    command: &PhoneCommand,
    mark: Option<gpui::AnyElement>,
    cx: &mut Context<ChromeView>,
) -> gpui::AnyElement {
    let ink = view.ink(cx);
    let color = if command.destructive { ink.danger } else { ink.text };
    let (id, enabled) = (command.id, command.enabled);
    let row = row(format!("phone-command-{id}"), &command.title, color, cx, move |this, cx| {
        if enabled {
            this.choose(ChromeEvent::Command(id), cx);
        }
    })
    .children(mark);
    if enabled { row.into_any_element() } else { row.opacity(Touch::DIMMED).into_any_element() }
}

/// A menu row named `id`, which a test finds it by.
fn row(
    id: String,
    title: &str,
    color: u32,
    cx: &mut Context<ChromeView>,
    press: impl Fn(&mut ChromeView, &mut Context<ChromeView>) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::ElementId::Name(id.clone().into()))
        .debug_selector(move || id)
        .role(gpui::Role::MenuItem)
        .flex_none()
        .h(px(Touch::MENU_ROW))
        .px(px(Touch::MARGIN))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(Chrome::SPACE_GROUP))
        .active(|style| style.bg(paint(Touch::MENU_PRESSED.0, Touch::MENU_PRESSED.1)))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            press(this, cx);
        }))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(Touch::BODY))
                .text_color(paint(color, 1.0))
                .child(title.to_owned()),
        )
}
