//! Searchable workspace commands and terminals, presented above the canvas.

use gpui::{
    Context, Entity, EventEmitter, IntoElement, KeyDownEvent, Render, Role, ScrollHandle, Window,
    div, prelude::*, px, rgb,
};
use tether_desktop_core::split::PaneId;
use tether_ui::{Chrome, Rect};
use tether_ui_gpui::{FieldEvent, FormStyle, Ink, TextField};

use crate::commands::Command;

#[derive(Clone)]
pub(crate) enum Pick {
    Command(Command),
    Terminal(PaneId),
    Host(String),
    AddTunnel,
    Connect(String, tether_desktop_core::hosts::ConnectionMethod),
    Plugin { pane: PaneId, plugin: String, command: String },
}

pub(crate) struct Entry {
    pub title: String,
    pub detail: String,
    pub pick: Pick,
}

pub(crate) enum Event {
    Choose(Pick),
    Close,
}

pub(crate) struct Palette {
    field: Entity<TextField>,
    entries: Vec<Entry>,
    matching: Vec<usize>,
    selected: usize,
    scroll: ScrollHandle,
    /// The workspace's, so the palette is the theme's colours as its menus are.
    ink: Ink,
}

impl EventEmitter<Event> for Palette {}

pub(crate) fn bounds(width: f32, height: f32) -> Rect {
    let width_of_panel = 480.0f32.min((width - 2.0 * Chrome::MARGIN).max(0.0));
    let top = Chrome::TITLEBAR + Chrome::MARGIN;
    Rect {
        x: (width - width_of_panel) / 2.0,
        y: top,
        width: width_of_panel,
        height: 340.0f32.min((height - top - Chrome::STATUS - Chrome::MARGIN).max(0.0)),
    }
}

impl Palette {
    pub(crate) fn new(
        entries: Vec<Entry>,
        placeholder: &str,
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let style = FormStyle {
            placeholder: placeholder.into(),
            secure: false,
            subtle: ink.subtle,
            subtle_alpha: ink.subtle_alpha,
            leading: true,
        };
        let field = cx.new(|cx| TextField::form("", style, ink.text, ink.accent, cx));
        let focus = field.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
        cx.subscribe(&field, |this, _, event: &FieldEvent, cx| match event {
            FieldEvent::Changed(text) => {
                this.matching = matching(&this.entries, text);
                this.selected = 0;
                this.scroll.scroll_to_item(0);
                cx.notify();
            }
            FieldEvent::Submit(_) => this.choose(this.selected, cx),
            FieldEvent::Cancel => cx.emit(Event::Close),
        })
        .detach();
        Self {
            field,
            matching: (0..entries.len()).collect(),
            entries,
            selected: 0,
            scroll: ScrollHandle::new(),
            ink,
        }
    }

    fn choose(&self, row: usize, cx: &mut Context<Self>) {
        if let Some(&index) = self.matching.get(row) {
            cx.emit(Event::Choose(self.entries[index].pick.clone()));
        }
    }
}

fn matching(entries: &[Entry], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            let label = format!("{} {}", entry.title, entry.detail).to_lowercase();
            query.split_whitespace().all(|word| label.contains(word))
        })
        .map(|(index, _)| index)
        .collect()
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ink = self.ink;
        let rows = self.matching.iter().enumerate().map(|(row, &index)| {
            let entry = &self.entries[index];
            let selected = row == self.selected;
            div()
                .id(("result", index))
                .role(Role::Button)
                .aria_label(entry.title.clone())
                .aria_description(entry.detail.clone())
                .aria_selected(selected)
                .when(selected, |row| row.aria_active_descendant())
                .flex()
                .flex_none()
                .items_center()
                .gap(px(Chrome::SPACE_GROUP))
                .h(px(30.0))
                .px(px(Chrome::SPACE_GROUP))
                .rounded(px(Chrome::ROW_RADIUS))
                .when(selected, |row| row.bg(rgb(ink.accent).opacity(Chrome::SELECTION_OPACITY)))
                .hover(|row| row.bg(rgb(ink.text).opacity(0.06)))
                .on_click(cx.listener(move |this, _, _, cx| this.choose(row, cx)))
                .child(div().flex_1().min_w(px(0.0)).truncate().child(entry.title.clone()))
                .when(!entry.detail.is_empty(), |row| {
                    row.child(
                        div()
                            .max_w(px(150.0))
                            .truncate()
                            .text_color(rgb(ink.subtle).opacity(ink.subtle_alpha))
                            .child(entry.detail.clone()),
                    )
                })
        });
        div()
            .id("workspace-search")
            .role(Role::Dialog)
            .aria_label("Workspace search")
            .size_full()
            .occlude()
            .overflow_hidden()
            .flex()
            .flex_col()
            .p(px(Chrome::SPACE_SMALL))
            .rounded(px(Chrome::SPACE_GROUP))
            .border_1()
            .border_color(rgb(ink.separator).opacity(ink.separator_alpha))
            .bg(rgb(ink.surface))
            .text_color(rgb(ink.text).opacity(ink.text_alpha))
            .text_size(px(Chrome::TITLE))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let next = match event.keystroke.key.as_str() {
                    "up" => this.selected.saturating_sub(1),
                    "down" => (this.selected + 1).min(this.matching.len().saturating_sub(1)),
                    _ => return,
                };
                this.selected = next;
                this.scroll.scroll_to_item(next);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div()
                    .flex_none()
                    .px(px(Chrome::SPACE_GROUP))
                    .h(px(36.0))
                    .flex()
                    .items_center()
                    .child(div().w_full().child(self.field.clone())),
            )
            .child(
                div()
                    .id("workspace-search-results")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .children(rows)
                    .when(self.matching.is_empty(), |list| {
                        list.child(
                            div()
                                .p(px(Chrome::SPACE_GROUP))
                                .text_color(rgb(ink.subtle).opacity(ink.subtle_alpha))
                                .child("No matches"),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_searches_labels_and_details_without_reordering() {
        let entry = |title: &str, detail: &str| Entry {
            title: title.into(),
            detail: detail.into(),
            pick: Pick::Command(Command::NewTab),
        };
        let entries =
            [entry("Terminal", "Dardel"), entry("Editor", "Local"), entry("Login", "Dardel")];
        assert_eq!(matching(&entries, "DAR"), vec![0, 2]);
        assert_eq!(matching(&entries, "dar term"), vec![0]);
        assert!(matching(&entries, "missing").is_empty());
    }
}
