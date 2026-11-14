//! The host picker over the status bar: a search, the hosts, then add and
//! manage (`HostPicker`). It opens with the search focused and the first
//! row highlighted; the arrows and Emacs' keys move the highlight, Return
//! chooses it, Escape closes. While a query is typed the hosts are one
//! list, without the hairline between live and idle.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    ClickEvent, Context, Entity, IntoElement, KeyDownEvent, MouseDownEvent, Stateful, Subscription,
    Window, div, prelude::*, px, rgb,
};

use super::{ChromeEvent, ChromeView, HostRow, Ink};
use crate::field::{FieldEvent, FormStyle, TextField};
use crate::icons::{Icon, Style, icon};
use crate::paint::{UI_ROW, hit, named, paint, tip};
use crate::picking::{movement, navigate, reconcile};
use crate::{Chrome, Rect};

/// `UIStyle.pickerWidth`.
const PICKER_WIDTH: f32 = 280.0;
/// The search field's prompt (`HostPicker`).
const PROMPT: &str = "Find a host…";

/// The open picker's own state: its search, and the highlighted host.
#[derive(Default)]
pub struct Picker {
    search: Option<(Entity<TextField>, Subscription)>,
    query: String,
    /// An index into the hosts the view was given.
    highlight: Option<usize>,
    /// Where the host cluster painted. A press on it is the cluster's own
    /// toggle; any other press outside the picker closes it.
    pub(super) cluster: Rc<Cell<Option<Rect>>>,
}

/// The hosts `query` matches, by index, in the order given. A host matches
/// on its name or its caption, which holds the address.
fn matching(hosts: &[HostRow], query: &str) -> Vec<usize> {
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
        let ink = self.ink;
        let style = FormStyle {
            placeholder: PROMPT.to_owned(),
            secure: false,
            subtle: ink.subtle,
            subtle_alpha: ink.subtle_alpha,
            leading: true,
        };
        let field = cx.new(|cx| TextField::form("", style, ink.text, ink.accent, cx));
        window.focus(&field.read(cx).focus_handle().clone(), cx);
        let events = cx.subscribe(&field, |this, _, event: &FieldEvent, cx| match event {
            FieldEvent::Changed(text) => {
                this.picker.query = text.clone();
                let shown = matching(&this.hosts, text);
                this.picker.highlight = reconcile(this.picker.highlight, &shown);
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

    fn move_highlight(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(movement) = movement(&event.keystroke) else { return };
        let shown = matching(&self.hosts, &self.picker.query);
        self.picker.highlight = navigate(self.picker.highlight, movement, &shown);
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
    // Outer hairline, inner padding, the search and its margin, one row each,
    // a divider's margins, then the footer's margin, padding, rule and
    // button. Border-box, no collapsing. Sized for every host, so a query
    // does not move the frame the terminal leaves clear.
    let height = Chrome::HAIRLINE * 2.0
        + Chrome::SPACE_SMALL * 2.0
        + UI_ROW
        + Chrome::SPACE_SMALL
        + (rows * UI_ROW + dividers * (Chrome::SPACE_SMALL * 2.0 + Chrome::HAIRLINE))
            .min(8.0 * UI_ROW)
        + Chrome::SPACE_SMALL
        + Chrome::SPACE_SMALL
        + Chrome::HAIRLINE
        + UI_ROW;
    let bottom = Chrome::STATUS + Chrome::SPACE_SMALL;
    let height = height.min((window_height - bottom - Chrome::TITLEBAR).max(0.0));
    (height > 0.0).then_some(Rect {
        x: Chrome::SPACE_INSET,
        y: window_height - bottom - height,
        width: PICKER_WIDTH,
        height,
    })
}

pub(super) fn host_picker(view: &ChromeView, cx: &mut Context<ChromeView>) -> gpui::Div {
    let ink = view.ink;
    let footer = picker_footer(view, cx);
    let grouped = view.picker.query.trim().is_empty();
    let rows: Vec<gpui::AnyElement> = matching(&view.hosts, &view.picker.query)
        .into_iter()
        .flat_map(|index| {
            let host = &view.hosts[index];
            let divider = (grouped && host.divider_above).then(|| picker_divider(ink));
            divider
                .into_iter()
                .map(IntoElement::into_any_element)
                .chain(std::iter::once(host_row(view, index, host, cx).into_any_element()))
        })
        .collect();
    let search = view.picker.search.as_ref().map(|(field, _)| search_row(ink, field));
    // `UIStyle.pickerWidth`. Sits on the terminal hole, just above the host bar.
    // The terminal's surface covers this rect; `host_picker_frame` is the hole it leaves.
    div()
        .debug_selector(|| "host-picker".to_owned())
        .absolute()
        .occlude()
        .left(px(Chrome::SPACE_INSET))
        .bottom(px(Chrome::STATUS + Chrome::SPACE_SMALL))
        .w(px(PICKER_WIDTH))
        .h(
            px(host_picker_frame(view.workspace.height, &view.hosts)
                .map_or(0.0, |rect| rect.height)),
        )
        .rounded(px(Chrome::POPOVER_RADIUS))
        // A border, not a fill showing round the body: a body that lets the
        // backdrop through would let that fill through too.
        .border_1()
        .border_color(paint(ink.separator, ink.separator_alpha))
        .bg(view.popover_fill())
        .capture_key_down(cx.listener(ChromeView::move_highlight))
        // A press anywhere else — the terminal, the tabs, the empty bar —
        // closes it, as a popover does. The cluster toggles it itself.
        .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
            let (x, y) = (f32::from(event.position.x), f32::from(event.position.y));
            if !this.picker.cluster.get().is_some_and(|cluster| cluster.contains(x, y)) {
                this.close_host_picker(cx);
            }
        }))
        .child(picker_body(search, rows, footer))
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

/// The picker's inside: the search, the scrolling rows, the footer.
fn picker_body(
    search: Option<gpui::Div>,
    rows: Vec<gpui::AnyElement>,
    footer: gpui::Div,
) -> gpui::Div {
    div()
        .size_full()
        .p(px(Chrome::SPACE_SMALL))
        .flex()
        .flex_col()
        .children(search)
        .child(
            div()
                .id("host-picker-rows")
                .debug_selector(|| "host-picker-rows".to_owned())
                .flex_1()
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .children(rows),
        )
        .child(footer)
}

/// Under the list, as the Mac's: add on the left, manage on the right.
fn picker_footer(view: &ChromeView, cx: &mut Context<ChromeView>) -> gpui::Div {
    let ink = view.ink;
    div()
        .flex_none()
        .mt(px(Chrome::SPACE_SMALL))
        .pt(px(Chrome::SPACE_SMALL))
        .border_t_1()
        .border_color(paint(ink.separator, ink.separator_alpha))
        .flex()
        .flex_row()
        .items_center()
        .child(picker_action(view, "add-host", Icon::Plus, "Add host", ChromeEvent::AddHost, cx))
        .child(div().flex_1())
        .child(picker_action(
            view,
            "manage-hosts",
            Icon::List,
            "Manage hosts",
            ChromeEvent::ManageHosts,
            cx,
        ))
}

/// The hairline between live hosts and the idle ones.
fn picker_divider(ink: Ink) -> gpui::Div {
    div()
        .flex_none()
        .my(px(Chrome::SPACE_SMALL))
        .h(px(Chrome::HAIRLINE))
        .bg(paint(ink.separator, ink.separator_alpha))
}

/// One host: its presence dot, its name, its shortcut and a check when current.
fn host_row(
    view: &ChromeView,
    index: usize,
    host: &HostRow,
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.ink;
    let dot = div()
        .flex_none()
        .w(px(Chrome::PRESENCE))
        .h(px(Chrome::PRESENCE))
        .rounded(px(Chrome::PRESENCE / 2.0));
    let dot = if host.live { dot.bg(paint(ink.presence, 1.0)) } else { dot };
    let hint = host.shortcut.map(|n| named(&ink, &format!("⌘{n}"), Chrome::DETAIL, false, false));
    let check = host.current.then(|| {
        icon(view.symbols.as_deref(), Icon::Check, Style::Accessory, ink.text, ink.text_alpha)
    });
    hit(
        ("host-row", index),
        "host-row",
        false,
        ink,
        cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.send(ChromeEvent::PickHost(index), cx);
        }),
    )
    .aria_label(host.name.clone())
    .aria_description(host.caption.clone())
    .aria_selected(host.current)
    .when(view.picker.highlight == Some(index), |row| {
        row.bg(rgb(ink.accent).opacity(Chrome::SELECTION_OPACITY))
    })
    .h(px(UI_ROW))
    .debug_selector(move || format!("host-row-{index}"))
    .flex_none()
    .px(px(Chrome::SPACE_GROUP))
    .flex()
    .items_center()
    .gap(px(Chrome::SPACE_INLINE))
    .tooltip(tip(host.caption.clone(), ink))
    .child(dot)
    .child(named(&ink, &host.name, Chrome::TITLE, false, true))
    .child(div().flex_1())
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
    cx: &mut Context<ChromeView>,
) -> Stateful<gpui::Div> {
    let ink = view.ink;
    hit(
        id,
        id,
        false,
        ink,
        cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.send(event.clone(), cx);
        }),
    )
    .aria_label(help)
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .size(px(UI_ROW))
    .tooltip(tip(help.to_owned(), ink))
    .child(icon(view.symbols.as_deref(), symbol, Style::Symbol, ink.subtle, ink.subtle_alpha))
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
