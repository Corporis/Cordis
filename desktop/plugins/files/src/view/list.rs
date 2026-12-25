//! The rows of the directory, and under them the copies in flight.

use std::path::Path;
#[cfg(not(windows))]
use std::path::PathBuf;
use std::sync::Arc;

use cordis_plugin_draw::DraggedPaths;
use cordis_ui::phone::Touch;
use cordis_ui::{Chrome, Icon};
use cordis_ui_gpui::grouped::{self, ListInk};
use cordis_ui_gpui::{Ink, Style, TextField, tip};
use gpui::{
    Context, Entity, ExternalPaths, FocusHandle, IntoElement, MouseButton, ParentElement, Render,
    Role, SharedString, Styled, Window, div, prelude::*, px, svg, uniform_list,
};
#[cfg(not(windows))]
use gpui::{ExternalDragPayload, FileDragPaths};

use super::{color, hairline};
use cordis_plugin_files_core::actions::Click;
use cordis_plugin_files_core::model::{Face, Inner, Row};
use cordis_plugin_files_core::transfers::{Direction, TransferRow};

pub(super) const ROW_HEIGHT: f32 = 22.0;

/// Rows are one height, so only the ones in view are asked for and built.
pub(super) fn body(
    inner: &Arc<Inner>,
    face: &Face,
    renaming: Option<(String, Entity<TextField>)>,
    focus: &FocusHandle,
    ink: Ink,
    phone: bool,
    #[cfg(windows)] scroll: &gpui::UniformListScrollHandle,
) -> gpui::UniformList {
    let inner = Arc::clone(inner);
    let focus = focus.clone();
    let count = face.count;
    let list = uniform_list("files-list", face.count, move |range, _, cx| {
        let symbols = cordis_ui_gpui::panel_symbols(cx);
        let list_ink = ListInk::of(cx);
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
                let index = first + offset;
                if phone {
                    // A grouped list's cell keeps the screen's margins.
                    let cell =
                        phone_row(&inner, row, (index, count), field, list_ink, symbols.as_deref());
                    return div().w_full().px(px(Touch::MARGIN)).child(cell).into_any_element();
                }
                row_view(&inner, row, index, field, &focus, (ink, symbols.as_deref()))
                    .into_any_element()
            })
            .collect::<Vec<_>>()
    })
    .flex_1()
    .when(phone, |list| list.pb(px(Touch::MARGIN)));
    #[cfg(windows)]
    let list = list.track_scroll(scroll).min_h(px(ROW_HEIGHT));
    list
}

fn row_view(
    inner: &Arc<Inner>,
    row: &Row,
    index: usize,
    field: Option<Entity<TextField>>,
    focus: &FocusHandle,
    (ink, symbols): (Ink, Option<&dyn cordis_ui_gpui::Symbols>),
) -> gpui::Stateful<gpui::Div> {
    let height = ROW_HEIGHT;
    let mark_width = ROW_HEIGHT;
    let (open, menu) = (Arc::clone(inner), Arc::clone(inner));
    let (path, menu_path) = (row.path.clone(), row.path.clone());
    let focus = focus.clone();
    let icon = if row.directory {
        let mark = if row.expanded { Icon::ChevronDown } else { Icon::ChevronRight };
        let glyph = svg()
            .path(mark.path())
            .size(px(Chrome::DETAIL))
            .text_color(color(ink.subtle, ink.subtle_alpha));
        let inner = Arc::clone(inner);
        let folder = row.path.clone();
        div()
            .id("disclosure")
            .flex_none()
            .w(px(mark_width))
            .h(px(height))
            .flex()
            .items_center()
            .justify_center()
            .role(Role::Button)
            .aria_label(if row.expanded { "Collapse folder" } else { "Expand folder" })
            .child(glyph)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let folder = folder.clone();
                inner.spawn(|this| Box::pin(async move { this.toggle_folder(folder).await }));
            })
            .into_any_element()
    } else {
        let (symbol, portable) = file_mark(Path::new(&row.path));
        let glyph = cordis_ui_gpui::panel_mark(symbols, symbol, Some(portable), true, ink);
        div()
            .flex_none()
            .w(px(mark_width))
            .h(px(height))
            .flex()
            .items_center()
            .justify_center()
            .child(glyph)
            .into_any_element()
    };
    let name: gpui::AnyElement = match field {
        Some(field) => div().flex_1().min_w(px(0.0)).child(field).into_any_element(),
        None => div()
            .id(("files-name", index))
            .debug_selector(move || format!("files-name-{index}"))
            .min_w(px(0.0))
            .overflow_hidden()
            .when(cfg!(windows), |name| {
                name.flex_1().truncate().text_ellipsis_middle().tooltip(tip(row.name.clone(), ink))
            })
            .when(cfg!(windows) && row.hidden && !row.selected, |name| {
                name.text_color(color(ink.subtle, ink.text_alpha))
            })
            .child(row.name.clone())
            .into_any_element(),
    };
    let row_element = div()
        .id(SharedString::from(format!("files-row-{index}")))
        .debug_selector(move || format!("files-row-{index}"))
        .role(Role::Button)
        .aria_label(row.name.clone())
        .aria_selected(row.selected)
        .h(px(height))
        .pl(px(Chrome::SPACE_INLINE))
        .pr(px(Chrome::SPACE_INLINE))
        .flex()
        .items_center()
        .cursor_pointer()
        .when(row.selected, |row| {
            if let Some(outline) = cordis_ui_gpui::selection_outline(ink) {
                row.relative().child(outline)
            } else {
                row.bg(color(ink.accent, Chrome::SELECTION_OPACITY))
            }
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&focus, cx))
        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
            menu.row_menu(menu_path.clone());
            cx.stop_propagation();
        })
        .on_click(move |event, _, _| {
            let modifiers = event.modifiers();
            let click = Click {
                toggle: super::primary_modifier(modifiers),
                extend: modifiers.shift,
                double: event.click_count() >= 2,
            };
            if cfg!(windows) && !click.toggle && !click.extend && !click.double {
                open.select(&path);
            } else {
                open.click_row(path.clone(), click);
            }
        });
    let indent = px(row.depth as f32 * Chrome::ICON);
    let row_element = if cfg!(windows) {
        row_element
            .w_full()
            .min_w(px(0.0))
            .child(div().w(indent).max_w(gpui::relative(1.0 / 3.0)).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .gap(px(Chrome::SPACE_INLINE))
                    .child(icon)
                    .child(name),
            )
    } else {
        row_element
            .pl(px(Chrome::SPACE_INLINE) + indent)
            .gap(px(Chrome::SPACE_INLINE))
            .child(icon)
            .child(name)
    };
    let row_element = folder_drop(row_element, inner, row, ink);
    draggable(row_element, inner, row, ink)
}

/// A row on a phone: one cell of the grouped list every phone list is
/// (`cordis_ui_gpui::grouped`) — its mark, its name, and for a folder the
/// chevron a press follows into it. A press opens it as a click does;
/// pressing and holding shows its menu. `(index, count)`: its place in the
/// card, which the first and last round off.
fn phone_row(
    inner: &Arc<Inner>,
    row: &Row,
    (index, count): (usize, usize),
    field: Option<Entity<TextField>>,
    ink: ListInk,
    symbols: Option<&dyn cordis_ui_gpui::Symbols>,
) -> gpui::Stateful<gpui::Div> {
    let (open, menu) = (Arc::clone(inner), Arc::clone(inner));
    let (path, held) = (row.path.clone(), row.path.clone());
    let level = Touch::HOST_TILE + Touch::ROW_GAP;
    let indent = row.depth as f32 * level;
    let mark = if row.directory {
        grouped::mark(symbols, "folder.fill", Some(Icon::Files), Style::Row, (ink.accent, 1.0))
    } else {
        let (symbol, portable) = file_mark(Path::new(&row.path));
        grouped::mark(symbols, symbol, Some(portable), Style::Row, ink.subtle)
    };
    let name: gpui::AnyElement = match field {
        Some(field) => div().flex_1().min_w(px(0.0)).child(field).into_any_element(),
        None => grouped::words(row.name.clone(), false, None, ink)
            .id(("files-name", index))
            .debug_selector(move || format!("files-name-{index}"))
            .into_any_element(),
    };
    let chevron = row.directory.then(|| {
        grouped::mark(
            symbols,
            "chevron.right",
            Some(Icon::ChevronRight),
            Style::Caption,
            ink.tertiary,
        )
    });
    let last = index + 1 >= count;
    grouped::row(SharedString::from(format!("files-row-{index}")), false)
        .debug_selector(move || format!("files-row-{index}"))
        .role(Role::Button)
        .aria_label(row.name.clone())
        .aria_selected(row.selected)
        .pl(px(Touch::MARGIN + indent))
        .bg(gpui::rgb(if row.selected { ink.pressed } else { ink.cell }))
        .when(index == 0, |line| line.rounded_t(px(Touch::CARD_RADIUS)))
        .when(last, |line| line.rounded_b(px(Touch::CARD_RADIUS)))
        .children((index > 0).then(|| grouped::separator(grouped::TEXT_INSET + indent, ink)))
        .child(grouped::tile(mark))
        .child(name)
        .children(chevron)
        .active(move |style| style.bg(gpui::rgb(ink.pressed)))
        .on_click(move |_, _, _| open.click_row(path.clone(), Click::default()))
        .child(cordis_ui_gpui::grouped::held(move |_, _| menu.row_menu(held.clone())))
}

/// Choose from the name alone, including for entries on an SSH host.
fn file_mark(path: &Path) -> (&'static str, Icon) {
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or_default();
    match extension.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "avif" | "bmp" | "ico" | "heic"
        | "tif" | "tiff" => ("photo", Icon::Photo),
        "mp3" | "flac" | "m4a" | "wav" | "aac" | "ogg" | "opus" => ("music.note", Icon::Audio),
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" => ("film", Icon::Video),
        "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" | "zst" => ("archivebox", Icon::Archive),
        "csv" | "tsv" | "xls" | "xlsx" | "ods" | "numbers" => ("tablecells", Icon::Table),
        "pdf" => ("doc.richtext", Icon::Document),
        "md" | "mdx" | "rst" | "txt" | "log" | "doc" | "docx" | "rtf" | "odt" | "pages" => {
            ("doc.text", Icon::List)
        }
        "ppt" | "pptx" | "odp" | "keynote" => ("play.rectangle", Icon::Video),
        "json" | "yaml" | "yml" | "toml" | "ini" | "conf" | "cfg" | "xml" | "lock" => {
            ("slider.horizontal.3", Icon::Settings)
        }
        "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" => ("terminal", Icon::Terminal),
        "c" | "h" | "cpp" | "hpp" | "rs" | "go" | "py" | "js" | "jsx" | "ts" | "tsx" | "css"
        | "html" | "java" | "kt" | "rb" | "swift" | "lua" | "r" | "dart" | "sql" => {
            ("chevron.left.forwardslash.chevron.right", Icon::Code)
        }
        _ => match name {
            "Makefile" | "Dockerfile" | "Containerfile" => ("terminal", Icon::Terminal),
            ".gitignore" | ".gitattributes" | ".editorconfig" | ".env" => {
                ("slider.horizontal.3", Icon::Settings)
            }
            "README" | "LICENSE" => ("doc.text", Icon::List),
            _ => ("doc", Icon::Document),
        },
    }
}

/// A folder row takes files dropped on it from this machine (`FolderDrop`),
/// and this browser's own rows, which move into it; it shows it will while
/// they are over it.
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
    let element = element
        .drag_over::<ExternalPaths>(move |style, _, _, _| {
            style.bg(color(ink.accent, Chrome::SELECTION_OPACITY))
        })
        .on_drop(move |paths: &ExternalPaths, _, _| {
            let sources = paths.paths().iter().map(|path| path.display().to_string()).collect();
            receiving.receive_into(sources, folder.clone());
        });
    moves_into(element, inner, &row.path, ink, true)
}

/// `folder` takes this browser's own dragged rows, which move into it, and
/// files from this machine when `files` says it does. A row is not dropped
/// on itself.
pub(super) fn moves_into<E>(
    element: E,
    inner: &Arc<Inner>,
    folder: &str,
    ink: Ink,
    files: bool,
) -> E
where
    E: gpui::InteractiveElement + gpui::StatefulInteractiveElement,
{
    let (asked, moving) = (Arc::clone(inner), Arc::clone(inner));
    let (target, into) = (folder.to_owned(), folder.to_owned());
    element
        .drag_over::<DraggedPaths>(move |style, _, _, _| {
            style.bg(color(ink.accent, Chrome::SELECTION_OPACITY))
        })
        .can_drop(move |dragged, _, _| {
            if let Some(paths) = dragged.downcast_ref::<DraggedPaths>() {
                return asked.drag_is_ours() && !paths.0.contains(&target);
            }
            files && dragged.is::<ExternalPaths>()
        })
        .on_drop(move |paths: &DraggedPaths, _, _| moving.move_into(paths.0.clone(), into.clone()))
}

/// Into a terminal the row is its path; out of the window, its file once
/// a copy is here (`drag.rs`).
fn draggable(
    element: gpui::Stateful<gpui::Div>,
    inner: &Arc<Inner>,
    row: &Row,
    ink: Ink,
) -> gpui::Stateful<gpui::Div> {
    let started = Arc::clone(inner);
    let carried = inner.dragged_paths(&row.path);
    let name = match carried.len() {
        1 => row.name.clone(),
        count => format!("{count}"),
    };
    let element = element.on_drag(DraggedPaths(carried), move |paths, _, _, cx| {
        started.owns_drag();
        if let [path] = paths.0.as_slice() {
            started.drag_started(path);
        }
        cx.new(|_| Ghost { name: name.clone().into(), ink })
    });
    #[cfg(not(windows))]
    let element = {
        let leaving = Arc::clone(inner);
        element.external_drag_payload(move |paths: &DraggedPaths, _, _| {
            let [path] = paths.0.as_slice() else { return None };
            let local = leaving.dragged_copy(path)?;
            Some(ExternalDragPayload::Files(FileDragPaths::new([(PathBuf::from(local), false)])))
        })
    };
    element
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
            .rounded(px(ink.radius.row))
            .bg(color(ink.accent, Chrome::SELECTION_OPACITY))
            .text_size(px(Chrome::DETAIL))
            .text_color(color(ink.text, ink.text_alpha))
            .child(self.name.clone())
    }
}

/// Copies in flight, and the ones that failed: a row each, under the list.
pub(super) fn transfers(
    view: &super::FilesView,
    ink: Ink,
    cx: &mut Context<super::FilesView>,
) -> gpui::Div {
    let inner = &view.inner;
    let weak = cx.weak_entity();
    let rows = inner.transfers.rows();
    div()
        .flex()
        .flex_col()
        .when_some(inner.transfers.repeated_download(), |list, (_, name)| {
            list.child(
                div()
                    .px(px(Chrome::SPACE_INLINE))
                    .overflow_hidden()
                    .text_color(color(ink.accent, 1.0))
                    .child(format!("Already downloading: {name}")),
            )
        })
        .when(!rows.is_empty(), |list| {
            let items = rows.into_iter().map(|row| {
                let show = view.wide_transfers || view.hovered_transfer == Some(row.id);
                transfer_row(inner, row, ink, show, cx)
            });
            // The last child (row or scroll area) stretches to the sidebar width.
            let was_wide = view.wide_transfers;
            let list = list.child(hairline(ink)).on_children_prepainted(move |children, _, cx| {
                let Some(bounds) = children.last() else { return };
                let wide = bounds.size.width >= px(Chrome::INSPECTOR_IDEAL);
                if wide != was_wide {
                    let _ = weak.update(cx, |view, cx| {
                        view.wide_transfers = wide;
                        cx.notify();
                    });
                }
            });
            if cfg!(windows) {
                list.flex_none().max_h(gpui::relative(0.35)).child(
                    div()
                        .id("files-transfers")
                        .debug_selector(|| "files-transfers".to_owned())
                        .min_h(px(0.0))
                        .flex()
                        .flex_col()
                        .overflow_y_scroll()
                        .children(items),
                )
            } else {
                list.children(items)
            }
        })
}

fn transfer_row(
    inner: &Arc<Inner>,
    row: TransferRow,
    ink: Ink,
    show_speed: bool,
    cx: &mut Context<super::FilesView>,
) -> impl IntoElement + use<> {
    let failed = row.failure.is_some();
    let mark = match (failed, row.direction) {
        (true, _) => Icon::Warning,
        (false, Direction::Down) => Icon::Import,
        (false, Direction::Up) => Icon::OpenOutside,
        (false, Direction::Delete) => Icon::Trash,
    };
    let kind = tint(row.direction, ink);
    let stop = Arc::clone(inner);
    let (id, verb) = (row.id, if failed { "Dismiss" } else { "Stop" });
    let mark_tint = if failed { ink.warning } else { kind };
    let help = match (cfg!(windows), row.failure) {
        (true, Some(reason)) => format!("{}\n{reason}", row.name),
        (_, Some(reason)) => reason,
        (_, None) => row.name.clone(),
    };
    div()
        .h(px(ROW_HEIGHT))
        .when(row.highlighted, |line| line.bg(color(ink.accent, Chrome::SELECTION_OPACITY)))
        .when(cfg!(windows), |line| line.flex_none())
        .px(px(Chrome::SPACE_INLINE))
        .flex()
        .items_center()
        .gap(px(Chrome::SPACE_INLINE))
        .child(svg().path(mark.path()).size(px(Chrome::DETAIL)).text_color(color(mark_tint, 1.0)))
        .child(
            div()
                .id(SharedString::from(format!("files-transfer-name-{id}")))
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .when(cfg!(windows), |name| name.truncate().text_ellipsis_middle())
                .child(row.name.clone())
                .tooltip(tip(help, ink)),
        )
        .when_some(row.bytes_per_second.filter(|_| show_speed), |line, bytes| {
            let speed = if bytes < 1000 {
                format!("{bytes} B/s")
            } else {
                format!("{}/s", cordis_plugin::text::byte_count(bytes))
            };
            line.child(div().flex_none().text_color(color(ink.subtle, ink.text_alpha)).child(speed))
        })
        .when(!failed, |line| line.child(progress(row.fraction, kind, ink)))
        .child(
            div()
                .id(SharedString::from(format!("files-transfer-{id}")))
                .size(px(Chrome::ICON))
                .when(cfg!(windows), |action| {
                    action
                        .flex_none()
                        .role(Role::Button)
                        .aria_label(format!("{verb} transfer for {}", row.name))
                        .debug_selector(move || format!("files-transfer-{id}"))
                })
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
        .id(SharedString::from(format!("files-transfer-row-{id}")))
        .on_hover(cx.listener(move |view, inside: &bool, _, cx| {
            if *inside {
                view.hovered_transfer = Some(id);
            } else if view.hovered_transfer == Some(id) {
                view.hovered_transfer = None;
            }
            cx.notify();
        }))
}

/// Each kind of row in its own colour, from the style's roles, so a
/// download, an upload and a removal read apart at a glance and follow the
/// theme and `style.json`: down is the accent, up is presence, delete is
/// danger.
fn tint(direction: Direction, ink: Ink) -> u32 {
    match direction {
        Direction::Down => ink.accent,
        Direction::Up => ink.presence,
        Direction::Delete => ink.danger,
    }
}

fn progress(fraction: f32, fill: u32, ink: Ink) -> gpui::Div {
    const WIDTH: f32 = 48.0;
    div()
        .w(px(WIDTH))
        .h(px(Chrome::RAIL))
        .rounded(px(Chrome::RAIL / 2.0))
        .bg(color(ink.separator, ink.separator_alpha))
        .child(
            div()
                .h_full()
                .w(px(WIDTH * fraction.clamp(0.0, 1.0)))
                .rounded(px(Chrome::RAIL / 2.0))
                .bg(color(fill, 1.0)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A download, an upload and a removal each draw in their own role's
    /// colour, so the theme and `style.json` colour them.
    #[test]
    fn each_kind_of_row_draws_in_its_own_colour() {
        let ink = Ink::for_dark(true);
        let colours =
            [Direction::Down, Direction::Up, Direction::Delete].map(|kind| tint(kind, ink));
        assert_eq!(colours, [ink.accent, ink.presence, ink.danger]);
        assert!(colours[0] != colours[1] && colours[1] != colours[2] && colours[0] != colours[2]);
    }

    #[test]
    fn filenames_select_icons_even_on_remote_paths() {
        for (name, symbol) in [
            ("image.PNG", "photo"),
            ("movie.mp4", "film"),
            ("audio.flac", "music.note"),
            ("book.pdf", "doc.richtext"),
            ("data.csv", "tablecells"),
            ("main.rs", "chevron.left.forwardslash.chevron.right"),
            ("logs.tar.gz", "archivebox"),
            (".gitignore", "slider.horizontal.3"),
            ("unknown", "doc"),
        ] {
            assert_eq!(file_mark(&Path::new("/remote").join(name)).0, symbol);
        }
    }
}
