//! Terminal switcher, vertical tools menu and contextual menus: a rounded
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

use super::{ChromeEvent, ChromeView, Menu, glyph_in};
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
    let tools = menu == Menu::Commands;
    let sheet = match menu {
        Menu::Title => Some("Terminals"),
        Menu::Shell => Some(view.phone.shell_title.as_str()),
        _ => None,
    };
    let available = width - phone.insets.left - phone.insets.right;
    let card_width = if tools {
        Touch::TARGET + 8.0
    } else if sheet.is_some() {
        (available - 2.0 * Touch::SHEET_MARGIN).min(520.0)
    } else {
        Touch::MENU_WIDTH.min(available - Touch::MARGIN * 2.0)
    };
    let floor = view.workspace.height - phone.insets.bottom.max(Touch::SHEET_MARGIN);
    let (left, top) = match menu {
        Menu::Commands => (
            width - phone.insets.right - Touch::NAV_MARGIN - (Touch::TARGET + card_width) / 2.0,
            bar.y + bar.height,
        ),
        Menu::Shell => (phone.insets.left + (available - card_width) / 2., bar.y + bar.height + 6.),
        Menu::Title => (
            phone.insets.left + (available - card_width) / 2.0,
            (floor - 510.0).max(bar.y + bar.height + 6.0),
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
        Menu::Shell => Vec::new(),
        Menu::Title => title_sections(view, cx),
        Menu::Commands => command_sections(view, cx),
        Menu::Host(index, _) => host_sections(view, index, cx),
        Menu::Terminal(_) => terminal_sections(view, cx),
    };
    let ink = view.ink(cx);
    // Longer than the room it has, it scrolls, as a context menu does.
    let mut card = div()
        .id("phone-menu")
        .debug_selector(|| "phone-menu".into())
        .when(tools, |card| card.py(px(4.0)).items_center())
        .min_h(px(0.0))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .when(sheet.is_some(), |card| card.px(px(6.0)).pb(px(10.0)));
    if menu == Menu::Shell {
        card = card.children(view.phone.shell_panel.clone());
    }
    for (index, (header, rows)) in sections.into_iter().enumerate() {
        if index > 0 {
            card = card.child(
                div()
                    .flex_none()
                    .h(px(if sheet.is_some() || tools {
                        Touch::SEPARATOR
                    } else {
                        Touch::MENU_SECTION_GAP
                    }))
                    .when(tools, |line| line.w(px(26.0)).my(px(3.0)))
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
            if at > 0 && !tools {
                card = card.child(
                    div()
                        .flex_none()
                        .h(px(Touch::SEPARATOR))
                        .when(sheet.is_some(), |rule| rule.mx(px(Touch::MARGIN)))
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
    // The terminal is a sibling behind this layer. Occlude even at the
    // scroll limits and on the backdrop, where the scroller consumes nothing.
    let mut layer =
        div().absolute().size_full().occlude().on_scroll(|_, _, cx| cx.stop_propagation());
    if lifted.is_some() || sheet.is_some() {
        layer = layer.bg(paint(cordis_ui::ink::system::BLACK, Touch::SCRIM));
    }
    let room = if sheet.is_some() {
        (floor - top).max(Touch::MENU_ROW)
    } else {
        (view.workspace.height - top - phone.insets.bottom - 8.0).max(Touch::MENU_ROW)
    };
    let dismiss = move |this: &mut ChromeView, cx: &mut Context<ChromeView>| {
        if menu == Menu::Shell {
            this.choose(ChromeEvent::ClosePlugin, cx);
        } else {
            this.phone.menu = None;
            cx.notify();
        }
    };
    let heading = sheet.map(|title| {
        let close = super::bar_button(view, "phone-dismiss", "Close", cx, dismiss)
            .bg(paint(ink.text, 0.11))
            .child(super::glyph(view, "xmark", Some(Icon::Close), "×", ink.text, 1.0));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(8.0))
            .child(div().w(px(40.0)).h(px(5.0)).rounded_full().bg(paint(ink.subtle, 0.5)))
            .child(
                div()
                    .w_full()
                    .h(px(62.0))
                    .px(px(18.0))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(22.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title.to_owned()),
                    )
                    .child(close),
            )
    });
    // Opened, it grows out of what opened it and comes up, as a menu does.
    let opening = gpui::SharedString::from(format!("phone-menu-open-{menu:?}"));
    layer
        .children(lifted)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &MouseDownEvent, _, cx| dismiss(this, cx)),
        )
        .child(
            div()
                .absolute()
                .left(px(left))
                .when(sheet.is_none(), |card| card.top(px(top)))
                .when(sheet.is_some(), |card| {
                    card.bottom(px(phone.insets.bottom.max(Touch::SHEET_MARGIN)))
                        .border_1()
                        .border_color(paint(ink.text, 0.18))
                })
                .w(px(card_width))
                .when(tools, |card| card.border_1().border_color(paint(ink.text, 0.16)))
                .rounded(px(if tools {
                    card_width / 2.0
                } else if sheet.is_some() {
                    Touch::SHEET_RADIUS
                } else {
                    Touch::MENU_RADIUS
                }))
                .overflow_hidden()
                .bg(paint(view.phone.colors.menu, if sheet.is_some() { 0.97 } else { 1.0 }))
                .shadow_lg()
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(measure(cx.entity()))
                .children(heading)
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
    let mut sections: Vec<Section> = view
        .phone
        .groups
        .iter()
        .map(|group| {
            let rows = group
                .terminals
                .iter()
                .map(|choice| super::terminal_row(view, choice, None, cx))
                .collect();
            (Some(group.host.clone()), rows)
        })
        .collect();
    let ink = view.ink(cx);
    let actions: Vec<_> = view
        .phone
        .commands
        .iter()
        .flatten()
        .filter(|command| command.enabled && command.id != "find")
        .map(|command| {
            let id = command.id;
            row(
                format!("phone-command-{id}"),
                &command.title,
                if command.destructive { ink.danger } else { ink.text },
                cx,
                move |this, cx| this.choose(ChromeEvent::Command(id), cx),
            )
            .into_any_element()
        })
        .collect();
    if !actions.is_empty() {
        sections.push((None, actions));
    }
    if let Some(command) = view.phone.new_terminal.as_ref().filter(|command| command.enabled) {
        let id = command.id;
        let new =
            row(format!("phone-command-{id}"), &command.title, 0xFFFFFF, cx, move |this, cx| {
                this.choose(ChromeEvent::Command(id), cx);
            })
            .mx(px(10.0))
            .my(px(12.0))
            .h(px(52.0))
            .rounded_full()
            .bg(paint(view.ink(cx).accent, 1.0))
            .text_center()
            .font_weight(gpui::FontWeight::SEMIBOLD);
        sections.push((None, vec![new.into_any_element()]));
    }
    sections
}

/// A single column aligned with the Tools button. Labels remain available
/// to VoiceOver. Omit actions that are unavailable on the current session.
fn command_sections(view: &ChromeView, cx: &mut Context<ChromeView>) -> Vec<Section> {
    let ink = view.ink(cx);
    let tool = |id: String, label: &str, symbol: &str, color: u32, event: ChromeEvent| {
        div()
            .id(gpui::ElementId::Name(id.clone().into()))
            .debug_selector(move || id)
            .role(gpui::Role::MenuItem)
            .aria_label(label.to_owned())
            .flex_none()
            .size(px(Touch::TARGET))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .active(move |style| style.bg(paint(ink.text, Touch::PRESSED)))
            .child(super::glyph(view, symbol, Icon::named(symbol), "◇", color, 1.0))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.choose(event.clone(), cx);
            }))
            .into_any_element()
    };
    let mut buttons: Vec<_> =
        view.accessories.iter().enumerate().filter(|(_, b)| !b.hidden && !b.status_meter).collect();
    // The shell picker stays first. Keep original indices for host dispatch.
    buttons.sort_by(|(_, a), (_, b)| b.shell.cmp(&a.shell).then_with(|| a.name.cmp(&b.name)));
    let plugins = buttons
        .into_iter()
        .map(|(i, b)| {
            tool(
                format!("phone-plugin-{i}"),
                &b.name,
                &b.symbol,
                ink.text,
                ChromeEvent::Accessory(i),
            )
        })
        .collect::<Vec<_>>();
    let mut actions = Vec::new();
    for command in view
        .phone
        .commands
        .iter()
        .flatten()
        .filter(|c| c.id == "find")
        .chain(&view.phone.new_terminal)
        .filter(|c| c.enabled)
    {
        let symbol = if command.id == "find" { "magnifyingglass" } else { "plus" };
        let row = tool(
            format!("phone-command-{}", command.id),
            &command.title,
            symbol,
            ink.text,
            ChromeEvent::Command(command.id),
        );
        actions.push(row);
    }
    let settings = vec![tool(
        "phone-tools-settings".into(),
        "Settings",
        "gearshape",
        ink.text,
        ChromeEvent::Settings,
    )];
    [plugins, actions, settings]
        .into_iter()
        .filter(|rows| !rows.is_empty())
        .map(|rows| (None, rows))
        .collect()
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
                    .h(px(56.0))
                    .flex_row_reverse()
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
