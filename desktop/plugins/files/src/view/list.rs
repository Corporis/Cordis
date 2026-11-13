//! The rows of the directory, and under them the copies in flight.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    Context, Entity, ExternalDragPayload, ExternalPaths, FileDragPaths, FocusHandle, IntoElement,
    MouseButton, ParentElement, Render, Role, SharedString, Styled, Window, div, prelude::*, px,
    svg, uniform_list,
};
use tether_plugin::draw::DraggedPaths;
use tether_ui::{Chrome, Icon, Ink, TextField};

use super::header::tip;
use super::{color, hairline};
use crate::actions::Click;
use crate::model::{Face, Inner, Row};
use crate::transfers::{Direction, TransferRow};

const ROW_HEIGHT: f32 = 22.0;

/// Rows are one height, so only the ones in view are asked for and built.
pub(super) fn body(
    inner: &Arc<Inner>,
    face: &Face,
    renaming: Option<(String, Entity<TextField>)>,
    focus: &FocusHandle,
    ink: Ink,
) -> gpui::UniformList {
    let inner = Arc::clone(inner);
    let focus = focus.clone();
    uniform_list("files-list", face.count, move |range, _, _| {
        let first = range.start;
        inner
            .rows(range)
            .iter()
            .enumerate()
            .map(|(offset, row)| {
                let field = renaming
                    .as_ref()
                    .filter(|(path, _)| *path == row.path)
                    .map(|(_, field)| field.clone());
                row_view(&inner, row, first + offset, field, &focus, ink)
            })
            .collect()
    })
    .flex_1()
}

fn row_view(
    inner: &Arc<Inner>,
    row: &Row,
    index: usize,
    field: Option<Entity<TextField>>,
    focus: &FocusHandle,
    ink: Ink,
) -> gpui::Stateful<gpui::Div> {
    let (open, menu) = (Arc::clone(inner), Arc::clone(inner));
    let (path, menu_path) = (row.path.clone(), row.path.clone());
    let focus = focus.clone();
    let mark = if row.directory { Icon::ChevronRight } else { Icon::List };
    let name: gpui::AnyElement = match field {
        Some(field) => div().flex_1().min_w(px(0.0)).child(field).into_any_element(),
        None => div().min_w(px(0.0)).overflow_hidden().child(row.name.clone()).into_any_element(),
    };
    let row_element = div()
        .id(SharedString::from(format!("files-row-{index}")))
        .role(Role::Button)
        .aria_label(row.name.clone())
        .aria_selected(row.selected)
        .h(px(ROW_HEIGHT))
        .px(px(Chrome::SPACE_INLINE))
        .flex()
        .items_center()
        .gap(px(Chrome::SPACE_INLINE))
        .cursor_pointer()
        .when(row.selected, |row| row.bg(color(ink.accent, Chrome::SELECTION_OPACITY)))
        .child(
            svg()
                .path(mark.path())
                .size(px(Chrome::DETAIL))
                .text_color(color(ink.subtle, ink.subtle_alpha)),
        )
        .child(name)
        .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&focus, cx))
        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
            menu.row_menu(menu_path.clone());
            cx.stop_propagation();
        })
        .on_click(move |event, _, _| {
            let modifiers = event.modifiers();
            let click = Click {
                toggle: modifiers.platform,
                extend: modifiers.shift,
                double: event.click_count() >= 2,
            };
            open.click_row(path.clone(), click);
        });
    let row_element = folder_drop(row_element, inner, row, ink);
    draggable(row_element, inner, row, ink)
}

/// A folder row takes files dropped on it from this machine (`FolderDrop`),
/// and shows it will while they are over it.
fn folder_drop(
    element: gpui::Stateful<gpui::Div>,
    inner: &Arc<Inner>,
    row: &Row,
    ink: Ink,
) -> gpui::Stateful<gpui::Div> {
    if !row.directory {
        return element;
    }
    let (receiving, folder) = (Arc::clone(inner), row.path.clone());
    element
        .drag_over::<ExternalPaths>(move |style, _, _, _| {
            style.bg(color(ink.accent, Chrome::SELECTION_OPACITY))
        })
        .can_drop(|dragged, _, _| dragged.is::<ExternalPaths>())
        .on_drop(move |paths: &ExternalPaths, _, _| {
            let sources = paths.paths().iter().map(|path| path.display().to_string()).collect();
            receiving.receive_into(sources, folder.clone());
        })
}

/// Into a terminal the row is its path; out of the window, its file once
/// a copy is here (`drag.rs`).
fn draggable(
    element: gpui::Stateful<gpui::Div>,
    inner: &Arc<Inner>,
    row: &Row,
    ink: Ink,
) -> gpui::Stateful<gpui::Div> {
    let (started, leaving) = (Arc::clone(inner), Arc::clone(inner));
    let carried = inner.dragged_paths(&row.path);
    let name = match carried.len() {
        1 => row.name.clone(),
        count => format!("{count}"),
    };
    // One file can leave the window, once its copy is here; several stay inside.
    element
        .on_drag(DraggedPaths(carried), move |paths, _, _, cx| {
            if let [path] = paths.0.as_slice() {
                started.drag_started(path);
            }
            cx.new(|_| Ghost { name: name.clone().into(), ink })
        })
        .external_drag_payload(move |paths: &DraggedPaths, _, _| {
            let [path] = paths.0.as_slice() else { return None };
            let local = leaving.dragged_copy(path)?;
            Some(ExternalDragPayload::Files(FileDragPaths::new([(PathBuf::from(local), false)])))
        })
}

/// What follows the pointer while a row is dragged: its name.
struct Ghost {
    name: SharedString,
    ink: Ink,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let ink = self.ink;
        div()
            .px(px(Chrome::SPACE_INLINE))
            .py(px(Chrome::SPACE_TIGHT))
            .rounded(px(Chrome::ROW_RADIUS))
            .bg(color(ink.accent, Chrome::SELECTION_OPACITY))
            .text_size(px(Chrome::DETAIL))
            .text_color(color(ink.text, ink.text_alpha))
            .child(self.name.clone())
    }
}

/// Copies in flight, and the ones that failed: a row each, under the list.
pub(super) fn transfers(inner: &Arc<Inner>, ink: Ink) -> gpui::Div {
    let rows = inner.transfers.rows();
    div().flex().flex_col().when(!rows.is_empty(), |list| {
        list.child(hairline(ink))
            .children(rows.into_iter().map(|row| transfer_row(inner, row, ink)))
    })
}

fn transfer_row(inner: &Arc<Inner>, row: TransferRow, ink: Ink) -> gpui::Div {
    let failed = row.failure.is_some();
    let mark = match (failed, row.direction) {
        (true, _) => Icon::Warning,
        (false, Direction::Down) => Icon::Import,
        (false, Direction::Up) => Icon::OpenOutside,
    };
    let stop = Arc::clone(inner);
    let (id, verb) = (row.id, if failed { "Dismiss" } else { "Stop" });
    let tint = if failed { ink.warning } else { ink.subtle };
    div()
        .h(px(ROW_HEIGHT))
        .px(px(Chrome::SPACE_INLINE))
        .flex()
        .items_center()
        .gap(px(Chrome::SPACE_INLINE))
        .child(svg().path(mark.path()).size(px(Chrome::DETAIL)).text_color(color(tint, 1.0)))
        .child(
            div()
                .id(SharedString::from(format!("files-transfer-name-{id}")))
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(row.name.clone())
                .tooltip(tip(row.failure.clone().unwrap_or(row.name), ink)),
        )
        .when(!failed, |line| line.child(progress(row.fraction, ink)))
        .child(
            div()
                .id(SharedString::from(format!("files-transfer-{id}")))
                .size(px(Chrome::ICON))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(
                    svg()
                        .path(Icon::Close.path())
                        .size(px(Chrome::DETAIL))
                        .text_color(color(ink.text, ink.text_alpha)),
                )
                .tooltip(tip(verb, ink))
                .on_click(move |_, _, _| {
                    stop.transfers.stop(id);
                    stop.host.refresh();
                }),
        )
}

fn progress(fraction: f32, ink: Ink) -> gpui::Div {
    const WIDTH: f32 = 48.0;
    div()
        .w(px(WIDTH))
        .h(px(3.0))
        .rounded(px(1.5))
        .bg(color(ink.separator, ink.separator_alpha))
        .child(
            div()
                .h_full()
                .w(px(WIDTH * fraction.clamp(0.0, 1.0)))
                .rounded(px(1.5))
                .bg(color(ink.accent, 1.0)),
        )
}
