//! The host picker over the status bar: a search, the hosts, then add and
//! manage (`HostPicker`). It opens with the search focused and the first
//! row highlighted; the arrows and Emacs' keys move the highlight, Return
//! chooses it, Escape closes. While a query is typed the hosts are one
//! list, without the hairline between live and idle.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, ClickEvent, Context, Entity, FocusHandle, KeyDownEvent, MouseDownEvent, Role,
    ScrollHandle, Stateful, Subscription, Window, div, prelude::*, px,
};

use super::{ChromeEvent, ChromeView, HostRow, Ink};
use crate::field::{FieldEvent, FormStyle, Prompt, TextField};
use crate::icons::{Icon, Style, icon};
use crate::menu::{
    Layer, MENU_DIVIDER, MENU_GAP, MENU_ROW, MenuText, highlighted_ink, menu_action, menu_body,
    menu_choice, menu_divider, menu_dot, menu_footer, menu_frame, menu_height, menu_label,
    menu_line, menu_list, surface_fill,
};
use crate::paint::{UI_ROW, named, paint, tip};
use crate::picking::{movement, navigate, reconcile};
use cordis_ui::{Chrome, Rect};

/// The host picker's width.
const PICKER_WIDTH: f32 = 280.0;
/// The search field's prompt (`HostPicker`).
const PROMPT: &str = "Find a host…";

/// The open picker's own state: its search, and the highlighted host.
#[derive(Default)]
pub struct Picker {
    pub(super) search: Option<(Entity<TextField>, Subscription)>,
    query: String,
    /// An index into the hosts the view was given.
    highlight: Option<usize>,
    scroll: ScrollHandle,
    keyboard: Option<PickerKeyboard>,
    /// Where the host cluster painted. A press on it is the cluster's own
    /// toggle; any other press outside the picker closes it.
    pub(super) cluster: Rc<Cell<Option<Rect>>>,
}

struct PickerKeyboard {
    add: FocusHandle,
    manage: FocusHandle,
    return_to_status: bool,
}

impl Picker {
    fn reveal_highlight(&self, shown: &[usize]) {
        if let Some(position) = shown.iter().position(|&index| Some(index) == self.highlight) {
            self.scroll.scroll_to_item(position);
        }
    }
}

/// The hosts `query` matches, by index, in the order given. A host matches
/// on its name or its caption, which holds the address.
pub(super) fn matching(hosts: &[HostRow], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    hosts
        .iter()
        .enumerate()
        .filter(|(_, host)| {
            query.is_empty()
                || host.name.to_lowercase().contains(&query)
                || host.caption.to_lowercase().contains(&query)
        })
        .map(|(index, _)| index)
        .collect()
}

impl ChromeView {
    /// Opens the picker with its search focused (`hostPicker = true`).
    pub fn open_host_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keyboard = self.workspace.caption_buttons.then(|| PickerKeyboard {
            add: cx.focus_handle(),
            manage: cx.focus_handle(),
            return_to_status: self.status_has_focus(window),
        });
        let style = FormStyle {
            placeholder: PROMPT.to_owned(),
            secure: false,
            prompt: Prompt::Subtle,
            leading: true,
        };
        let field = cx.new(|cx| {
            TextField::form("", style, cx).with_focused_placeholder(self.workspace.caption_buttons)
        });
        window.focus(&field.read(cx).focus_handle().clone(), cx);
        let events = cx.subscribe(&field, |this, _, event: &FieldEvent, cx| match event {
            FieldEvent::Changed(text) => {
                this.picker.query = text.clone();
                let shown = matching(&this.hosts, text);
                this.picker.highlight = reconcile(this.picker.highlight, &shown);
                this.picker.reveal_highlight(&shown);
                cx.notify();
            }
            FieldEvent::Submit(_) => {
                if let Some(index) = this.picker.highlight {
                    this.send(ChromeEvent::PickHost(index), cx);
                }
            }
            FieldEvent::Cancel => this.close_host_picker(cx),
        });
        self.picker = Picker {
            search: Some((field, events)),
            query: String::new(),
            highlight: reconcile(None, &matching(&self.hosts, "")),
            cluster: self.picker.cluster.clone(),
            scroll: ScrollHandle::new(),
            keyboard,
        };
        self.host_open = true;
        cx.notify();
    }

    /// Closes the picker unanswered; the host takes the keyboard back.
    pub fn close_host_picker(&mut self, cx: &mut Context<Self>) {
        if self.host_open {
            self.send(ChromeEvent::HostPickerClosed, cx);
        }
    }

    /// The open picker's search field, which takes the keyboard when the
    /// picker is shown in a window of its own.
    pub fn host_picker_focus(&self, cx: &App) -> Option<FocusHandle> {
        let (field, _) = self.picker.search.as_ref().filter(|_| self.host_open)?;
        Some(field.read(cx).focus_handle().clone())
    }

    /// Whether the open picker's search field owns the keyboard.
    pub fn host_picker_has_focus(&self, window: &Window, cx: &App) -> bool {
        self.host_open
            && self
                .picker
                .search
                .as_ref()
                .is_some_and(|(field, _)| field.read(cx).focus_handle().is_focused(window))
    }

    fn picker_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(keyboard) = &self.picker.keyboard {
            let keys = &event.keystroke;
            let mods = keys.modifiers;
            if keys.key == "escape" && !mods.modified() {
                if keyboard.return_to_status {
                    self.focus_status(window, cx);
                }
                self.close_host_picker(cx);
                cx.stop_propagation();
                return;
            }
            let Some((field, _)) = &self.picker.search else { return };
            let search = field.read(cx).focus_handle();
            if keys.key == "tab" && !(mods.control || mods.alt || mods.platform || mods.function) {
                let order = [search, &keyboard.add, &keyboard.manage];
                let current =
                    order.iter().position(|handle| handle.is_focused(window)).unwrap_or(0);
                let step = if mods.shift { order.len() - 1 } else { 1 };
                let next = order[(current + step) % order.len()].clone();
                window.focus(&next, cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if !search.is_focused(window) {
                return;
            }
        }
        let Some(movement) = movement(&event.keystroke) else { return };
        let shown = matching(&self.hosts, &self.picker.query);
        self.picker.highlight = navigate(self.picker.highlight, movement, &shown);
        self.picker.reveal_highlight(&shown);
        cx.stop_propagation();
        cx.notify();
    }
}

/// Where the open host picker paints, in the window's top-left points.
/// `None` while it is closed or the list is empty: the view draws nothing then.
/// The terminal surface covers this rect and has to leave it clear.
pub fn host_picker_frame(window_height: f32, hosts: &[HostRow]) -> Option<Rect> {
    if hosts.is_empty() {
        return None;
    }
    let rows = hosts.len() as f32;
    let dividers = hosts.iter().filter(|host| host.divider_above).count() as f32;
    // Sized for every host, so a query does not move the frame the terminal leaves clear.
    let height = menu_height(rows * MENU_ROW + dividers * MENU_DIVIDER, true, true, 8.0 * MENU_ROW);
    let bottom = Chrome::STATUS + MENU_GAP;
    let height = height.min((window_height - bottom - Chrome::TITLEBAR).max(0.0));
    (height > 0.0).then_some(Rect {
        x: Chrome::SPACE_INSET,
        y: window_height - bottom - height,
        width: PICKER_WIDTH,
        height,
    })
}

/// The picker drawn in the chrome, just above the host bar, where
/// [`host_picker_frame`] says.
pub(super) fn host_picker(view: &ChromeView, cx: &mut Context<ChromeView>) -> gpui::Div {
    let frame = host_picker_frame(view.workspace.height, &view.hosts);
    picker_card(view, Layer::InWindow, cx)
        .absolute()
        .left(px(Chrome::SPACE_INSET))
        .bottom(px(Chrome::STATUS + MENU_GAP))
        .w(px(PICKER_WIDTH))
        .h(px(frame.map_or(0.0, |rect| rect.height)))
}

/// The picker filling a window of its own, which the host opens at
/// [`host_picker_frame`] when [`ChromeView::picker_window`] is set: over a
/// terminal drawn on a surface of its own, whose glass blurs it.
pub fn host_picker_in_window(chrome: &Entity<ChromeView>, cx: &mut App) -> gpui::AnyElement {
    chrome.update(cx, |view, cx| {
        picker_card(view, Layer::OwnWindow, cx).size_full().into_any_element()
    })
}

fn picker_card(view: &ChromeView, layer: Layer, cx: &mut Context<ChromeView>) -> gpui::Div {
    let ink = view.chrome_ink(cx);
    let footer = picker_footer(view, cx);
    let grouped = view.picker.query.trim().is_empty();
    let rows: Vec<gpui::AnyElement> = matching(&view.hosts, &view.picker.query)
        .into_iter()
        .map(|index| {
            let host = &view.hosts[index];
            let divider = (grouped && host.divider_above).then(|| menu_divider(ink));
            // The scroll handle addresses one list child per matching host.
            div()
                .flex_none()
                .children(divider)
                .child(host_row(view, index, host, cx))
                .into_any_element()
        })
        .collect();
    let search = view.picker.search.as_ref().map(|(field, _)| search_row(ink, field));
    let no_matches = view.workspace.caption_buttons && rows.is_empty();
    menu_frame(ink, surface_fill(&crate::tokens(cx), layer))
        .debug_selector(|| "host-picker".to_owned())
        .capture_key_down(cx.listener(ChromeView::picker_key_down))
        // A press anywhere else — the terminal, the tabs, the empty bar —
        // closes it, as a popover does. The cluster toggles it itself.
        .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
            let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
            if !this.picker.cluster.get().is_some_and(|cluster| cluster.contains(x, y)) {
                this.close_host_picker(cx);
            }
        }))
        .child(menu_body(
            search,
            menu_list("host-picker-rows", rows).track_scroll(&view.picker.scroll).when(
                no_matches,
                |list| {
                    list.child(
                        menu_line("host-picker-no-results")
                            .debug_selector(|| "host-picker-no-results".to_owned())
                            .role(Role::Status)
                            .child(menu_label(ink, "No matching hosts", MenuText::Detail)),
                    )
                },
            ),
            Some(footer),
        ))
}

/// The search: no box, only a hairline under it, its text at the leading edge.
fn search_row(ink: Ink, field: &Entity<TextField>) -> gpui::Div {
    div()
        .flex_none()
        .h(px(UI_ROW))
        .mb(px(Chrome::SPACE_SMALL))
        .px(px(Chrome::SPACE_GROUP))
        .flex()
        .items_center()
        .border_b_1()
        .border_color(paint(ink.separator, ink.separator_alpha))
        .text_size(px(Chrome::TITLE))
        .child(div().w_full().child(field.clone()))
}

/// Under the list, as the Mac's: add on the left, manage on the right.
fn picker_footer(view: &ChromeView, cx: &mut Context<ChromeView>) -> gpui::Div {
    let keyboard = view.picker.keyboard.as_ref();
    menu_footer(view.ink(cx))
        .child(picker_action(
            view,
            "add-host",
            Icon::Plus,
            "Add host",
            ChromeEvent::AddHost,
            keyboard.map(|keys| &keys.add),
            cx,
        ))
        .child(div().flex_1())
        .child(picker_action(
            view,
            "manage-hosts",
            Icon::List,
            "Manage hosts",
            ChromeEvent::ManageHosts,
            keyboard.map(|keys| &keys.manage),
            cx,
        ))
}

/// One host: its presence dot, its name, its shortcut and a check when current.
fn host_row(
    view: &ChromeView,
    index: usize,
    host: &HostRow,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let highlighted = view.picker.highlight == Some(index);
    let ink = if highlighted { highlighted_ink(view.chrome_ink(cx)) } else { view.chrome_ink(cx) };
    let dot = menu_dot(Some(paint(if host.live { ink.presence } else { ink.danger }, 1.0)));
    let state = if host.live { "Connected" } else { "Not connected" };
    let mut description = format!("{}, {state}", host.caption);
    let hint = host.shortcut.as_deref().map(|shortcut| {
        description.push_str(", ");
        description.push_str(shortcut);
        named(&ink, shortcut, Chrome::DETAIL, false, false)
    });
    let check = host.current.then(|| {
        icon(view.symbols.as_deref(), Icon::Check, Style::Accessory, ink.text, ink.text_alpha)
    });
    menu_choice(
        ("host-row", index),
        "host-row",
        highlighted,
        ink,
        cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.send(ChromeEvent::PickHost(index), cx);
        }),
    )
    .aria_label(host.name.clone())
    .aria_description(description)
    .aria_selected(host.current)
    .debug_selector(move || format!("host-row-{index}"))
    .tooltip(tip(host.caption.clone(), view.chrome_ink(cx)))
    // One highlight: the pointer's row is the keyboard's too, as in a menu.
    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
        if *hovered && this.picker.highlight != Some(index) {
            this.picker.highlight = Some(index);
            cx.notify();
        }
    }))
    .child(dot)
    .child(menu_label(ink, &host.name, MenuText::Title).flex_1())
    .children(hint)
    .child(div().flex_none().w(px(Chrome::ICON)).flex().justify_center().children(check))
}

/// One of the picker's icon buttons, named on hover.
fn picker_action(
    view: &ChromeView,
    id: &'static str,
    symbol: Icon,
    help: &str,
    event: ChromeEvent,
    focus: Option<&FocusHandle>,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.chrome_ink(cx);
    menu_action(
        id,
        id,
        help,
        icon(view.symbols.as_deref(), symbol, Style::Symbol, ink.subtle, ink.subtle_alpha),
        true,
        ink,
        cx.listener(move |this, _: &ClickEvent, _, cx| this.send(event.clone(), cx)),
    )
    .when_some(focus, |action, focus| {
        action
            .track_focus(focus)
            .border_1()
            .focus(move |style| style.border_color(paint(ink.accent, 1.0)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, caption: &str) -> HostRow {
        HostRow {
            name: name.into(),
            caption: caption.into(),
            live: false,
            current: false,
            shortcut: None,
            divider_above: false,
        }
    }

    #[test]
    fn a_query_matches_names_and_addresses_in_order() {
        let hosts = [
            row("localhost", "Local machine"),
            row("lab", "me@lab.example"),
            row("gpu", "me@10.0.0.4"),
        ];
        assert_eq!(matching(&hosts, ""), [0, 1, 2]);
        assert_eq!(matching(&hosts, " LAB "), [1]);
        assert_eq!(matching(&hosts, "me@"), [1, 2]);
        assert!(matching(&hosts, "nowhere").is_empty());
    }
}
