//! The browser, painted here. The host mounts it and does not draw a panel.
//!
//! Silent chrome: the only words in it are the files' own and their
//! directories'. Controls are symbols named on hover; the row's menu, which
//! is not window chrome, uses words and is drawn by the host.

mod fields;
mod header;
mod list;

use std::sync::Arc;

use cordis_plugin_draw::Canvas;
use cordis_ui::Chrome;
use cordis_ui::phone::Touch;
use cordis_ui_gpui::{Ink, TextField};
use gpui::{
    App, Context, Entity, FocusHandle, IntoElement, KeyDownEvent, Modifiers, MouseButton,
    ParentElement, PathPromptOptions, Render, SharedString, Styled, Subscription, Window, div,
    prelude::*, px,
};

#[cfg(windows)]
use cordis_plugin_files_core::actions::SelectionMove;
use cordis_plugin_files_core::model::{Ask, Inner};

pub(crate) fn color(rgb: u32, alpha: f32) -> gpui::Rgba {
    gpui::rgb(rgb).opacity(alpha)
}

fn primary_modifier(modifiers: Modifiers) -> bool {
    if cfg!(windows) { modifiers.control } else { modifiers.platform }
}

pub(crate) fn canvas(inner: Arc<Inner>) -> Canvas {
    Canvas::new(move |cx| {
        let view = cx.new(|cx| FilesView::new(Arc::clone(&inner), cx));
        let weak = view.downgrade();
        let redraw: Box<dyn Fn(&mut App) + Send> =
            Box::new(move |cx| _ = weak.update(cx, |_, cx| cx.notify()));
        (view.into(), redraw)
    })
}

/// A field this view made, and what it hears from it.
struct Editing {
    field: Entity<TextField>,
    _events: Subscription,
}

pub(crate) struct FilesView {
    inner: Arc<Inner>,
    /// The list's: the arrows, Space, Return and Delete arrive here.
    focus: FocusHandle,
    /// The row being renamed, by path, and its field.
    rename: Option<(String, Editing)>,
    find: Option<Editing>,
    find_ticket: u64,
    wide_transfers: bool,
    hovered_transfer: Option<u64>,
    #[cfg(windows)]
    scroll: gpui::UniformListScrollHandle,
    #[cfg(windows)]
    breadcrumbs: header::Breadcrumbs,
}

impl Render for FilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ink = cordis_ui_gpui::panel_ink(window, cx);
        let face = self.inner.face();
        let symbols = cordis_ui_gpui::panel_symbols(cx);
        // A phone's grouped list (`cordis_ui_gpui::grouped`): its controls
        // at the foot, and no rules between parts.
        let list_phone = cordis_ui_gpui::grouped::list_phone(cx);
        let phone = list_phone.is_some();
        // A field takes the keyboard as it opens: not while this draws.
        if self.fields_stale(&face) {
            cx.defer_in(window, |this, window, cx| this.sync_fields(window, cx));
        }
        if face.asking {
            cx.defer_in(window, |this, _, cx| this.ask(cx));
        }
        let focus = self.focus.clone();
        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            // A click the find field took keeps the keyboard there.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                if !focus.contains_focused(window, cx) {
                    window.focus(&focus, cx);
                }
            })
            .text_color(color(ink.text, ink.text_alpha))
            .text_size(px(if phone { Touch::BODY } else { Chrome::DETAIL }))
            .can_drop(|value, _, _| value.is::<gpui::ExternalPaths>())
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, _| {
                let sources = paths.paths().iter().map(|path| path.display().to_string()).collect();
                this.inner.receive(sources);
            }))
            .when(!phone, |root| {
                root.child(header::toolbar(&self.inner, &face, ink, symbols.as_deref(), None, cx))
                    .child(hairline(ink))
            })
            .child(header::middle(
                &self.inner,
                &face,
                self.find.as_ref().map(|find| &find.field),
                ink,
                phone,
                #[cfg(windows)]
                &mut self.breadcrumbs,
                cx,
            ))
            .when(!phone, |root| root.child(hairline(ink)))
            .children(
                face.editing_problem
                    .as_ref()
                    .map(|problem| warning("files-edit-warning", problem, ink)),
            )
            .children(
                face.problem.as_ref().map(|problem| warning("files-read-warning", problem, ink)),
            );
        #[cfg(windows)]
        let root = root.children(empty_status(&face, ink));
        let root = root
            .child(list::body(
                &self.inner,
                &face,
                self.renaming(),
                &self.focus,
                ink,
                phone,
                #[cfg(windows)]
                &self.scroll,
            ))
            .children(face.preview.as_ref().map(|preview| preview_pane(preview, ink)))
            .child(list::transfers(self, ink, cx))
            .children(list_phone.map(|phone| {
                header::toolbar(&self.inner, &face, ink, symbols.as_deref(), Some(phone), cx)
            }));
        #[cfg(windows)]
        let root = root.on_drag_move(cx.listener(Self::start_windows_file_drag));
        root
    }
}

impl FilesView {
    fn new(inner: Arc<Inner>, cx: &mut Context<Self>) -> Self {
        // Drawn in the app's style, which its fields read for themselves.
        cordis_ui_gpui::follow_style(cx);
        Self {
            inner,
            focus: cx.focus_handle(),
            rename: None,
            find: None,
            find_ticket: 0,
            wide_transfers: false,
            hovered_transfer: None,
            #[cfg(windows)]
            scroll: gpui::UniformListScrollHandle::new(),
            #[cfg(windows)]
            breadcrumbs: header::Breadcrumbs::default(),
        }
    }

    #[cfg(windows)]
    fn start_windows_file_drag(
        &mut self,
        event: &gpui::DragMoveEvent<cordis_plugin_draw::DraggedPaths>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use cordis_plugin_draw::WindowsFileDrag;

        if event.event.pressed_button != Some(MouseButton::Left)
            || gpui::Bounds::new(gpui::Point::default(), window.viewport_size())
                .contains(&event.event.position)
            || !self.inner.drag_is_ours()
        {
            return;
        }
        let Some(start) = cx.try_global::<WindowsFileDrag>().map(|drag| drag.0) else { return };
        let Some(paths) = self.inner.external_drag_paths(&event.drag(cx).0) else { return };
        if cx.stop_active_drag(window) {
            cx.stop_propagation();
            start(window, cx, paths);
        }
    }

    fn renaming(&self) -> Option<(String, Entity<TextField>)> {
        self.rename.as_ref().map(|(path, editing)| (path.clone(), editing.field.clone()))
    }

    /// The keys the list answers (`Browser.swift`'s `onKeyPress`): only
    /// while the list itself has the keyboard, not a field in it.
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        let keys = &event.keystroke;
        let modifiers = keys.modifiers;
        #[cfg(windows)]
        if matches!((keys.key.as_str(), modifiers.shift), ("menu", false) | ("f10", true))
            && !(modifiers.control || modifiers.alt || modifiers.platform || modifiers.function)
        {
            if !event.is_held {
                self.open_selection_menu(cx);
            }
            cx.stop_propagation();
            return;
        }
        #[cfg(windows)]
        if self.navigate_windows(event, false, cx) {
            return;
        }
        let primary = primary_modifier(modifiers);
        let rename = if cfg!(windows) { "f2" } else { "enter" };
        let inner = &self.inner;
        match keys.key.as_str() {
            "up" if (cfg!(windows) && modifiers.alt) || (!cfg!(windows) && primary) => {
                inner.go_up()
            }
            "down" if !cfg!(windows) && primary => {
                inner.open_selected();
            }
            "up" => inner.move_selection(-1),
            "down" => inner.move_selection(1),
            "left" if cfg!(windows) && modifiers.alt => inner.go_back(),
            "left" => inner.go_up(),
            "right" => inner.descend(),
            "space" => inner.toggle_look(),
            "enter" if cfg!(windows) => {
                inner.open_selected();
            }
            key if key == rename => match inner.chosen().as_slice() {
                [entry] => inner.begin_rename(&entry.path),
                _ => return,
            },
            "backspace" if cfg!(windows) => inner.go_back(),
            "backspace" | "delete" => inner.request_delete(),
            "f" if modifiers.control || primary => inner.begin_find(),
            "c" if primary => {
                if !inner.copy_chosen() {
                    return;
                }
            }
            "escape" if self.find.is_some() => inner.close_find(),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn find_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        #[cfg(windows)]
        if self.navigate_windows(event, true, cx) {
            return;
        }
        let step = match event.keystroke.key.as_str() {
            "up" => -1,
            "down" => 1,
            _ => return,
        };
        self.inner.move_selection(step);
        cx.stop_propagation();
    }

    #[cfg(windows)]
    fn navigate_windows(
        &self,
        event: &KeyDownEvent,
        finding: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let keys = &event.keystroke;
        let mods = keys.modifiers;
        if mods.alt || mods.control || mods.platform || mods.function {
            return false;
        }
        let movement = match keys.key.as_str() {
            "up" => SelectionMove::Relative(-1),
            "down" => SelectionMove::Relative(1),
            "home" if !finding => SelectionMove::First,
            "end" if !finding => SelectionMove::Last,
            "pageup" | "pagedown" => {
                let viewport = self.scroll.0.borrow().base_handle.bounds();
                let page = ((f32::from(viewport.size.height) / list::ROW_HEIGHT) as isize).max(1);
                SelectionMove::Relative(if keys.key == "pageup" { -page } else { page })
            }
            _ => return false,
        };
        if let Some(index) = self.inner.navigate_selection(movement, mods.shift) {
            self.reveal_row(index, cx);
        }
        cx.stop_propagation();
        true
    }

    #[cfg(windows)]
    fn reveal_row(&self, index: usize, cx: &mut Context<Self>) {
        self.scroll.scroll_to_item(index, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }

    #[cfg(windows)]
    fn open_selection_menu(&self, cx: &mut Context<Self>) {
        let Some(lead) = self.inner.selected() else { return };
        let Some(index) = self.inner.listed_index(&lead.path) else { return };
        let handle = self.scroll.0.borrow().base_handle.clone();
        let list = handle.bounds();
        if list.size.width <= px(0.0) || list.size.height <= px(0.0) {
            return;
        }
        let height = px(list::ROW_HEIGHT);
        let row_bottom = list.top() + handle.offset().y + height * (index + 1) as f32;
        let bottom = row_bottom.clamp(list.top() + height.min(list.size.height), list.bottom());
        let left = list.left() + px(Chrome::SPACE_INLINE).min(list.size.width);
        self.reveal_row(index, cx);
        self.inner.selection_menu(f32::from(left), f32::from(bottom));
    }

    /// Opens the panel a download or an upload is waiting on.
    fn ask(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = self.inner.take_ask() else { return };
        let options = match &ask {
            Ask::Upload { .. } => {
                PathPromptOptions { files: true, directories: false, multiple: true, prompt: None }
            }
            Ask::SaveTo { .. } => PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(SharedString::from("Download")),
            },
        };
        let answer = cx.prompt_for_paths(options);
        let inner = Arc::clone(&self.inner);
        cx.spawn(async move |_, _| {
            let chosen = match answer.await {
                Ok(Ok(chosen)) => chosen,
                Ok(Err(error)) => {
                    inner.fail(&error.to_string());
                    None
                }
                Err(_) => None,
            };
            let paths = chosen.map(|paths| paths.iter().map(|p| p.display().to_string()).collect());
            inner.answer(ask, paths);
        })
        .detach();
    }
}

pub(crate) fn hairline(ink: Ink) -> gpui::Div {
    div().h(px(Chrome::HAIRLINE)).bg(color(ink.separator, ink.separator_alpha))
}

fn warning(id: &'static str, problem: &str, ink: Ink) -> gpui::AnyElement {
    let panel = div().p(px(Chrome::SPACE_INLINE)).text_color(color(ink.warning, 1.0));
    if cfg!(windows) {
        panel
            .id(id)
            .debug_selector(move || id.to_owned())
            .role(gpui::Role::Alert)
            .aria_label(problem.to_owned())
            .flex()
            .items_start()
            .gap(px(Chrome::SPACE_INLINE))
            .child(
                gpui::svg()
                    .path(cordis_ui::Icon::Warning.path())
                    .size(px(Chrome::DETAIL))
                    .mt(px(Chrome::SPACE_TIGHT))
                    .flex_none()
                    .text_color(color(ink.warning, 1.0)),
            )
            .child(
                div()
                    .min_w(px(0.0))
                    .flex_1()
                    .whitespace_normal()
                    .line_clamp(3)
                    .child(problem.to_owned()),
            )
            .tooltip(cordis_ui_gpui::tip(problem.to_owned(), ink))
            .into_any_element()
    } else {
        panel.child(problem.to_owned()).into_any_element()
    }
}

#[cfg(windows)]
fn empty_status(
    face: &cordis_plugin_files_core::model::Face,
    ink: Ink,
) -> Option<gpui::AnyElement> {
    use cordis_plugin_files_core::paths::Base;
    if face.count != 0 || face.problem.is_some() {
        return None;
    }
    let (id, message) = if face.loading {
        ("files-loading", "Loading files…")
    } else if face.find_base == Some(Base::Here) {
        ("files-no-matches", "No matching files")
    } else {
        face.directory.as_ref()?;
        if face.has_entries && !face.hidden {
            ("files-only-hidden", "This folder contains hidden files only")
        } else {
            ("files-empty", "This folder is empty")
        }
    };
    Some(
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .role(gpui::Role::Status)
            .flex_none()
            .px(px(Chrome::SPACE_GROUP))
            .py(px(Chrome::SPACE_SMALL))
            .text_color(color(ink.text, ink.text_alpha))
            .child(message)
            .into_any_element(),
    )
}

/// The bytes of a short file, where there is no previewer.
fn preview_pane(preview: &str, ink: Ink) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .max_h(px(Chrome::PREVIEW_MAX_HEIGHT))
        .when(cfg!(windows), |preview| preview.min_h(px(0.0)))
        .child(hairline(ink))
        .child(
            div()
                .id("files-preview")
                .flex_1()
                .when(cfg!(windows), |preview| preview.min_h(px(0.0)))
                .p(px(Chrome::SPACE_INLINE))
                .overflow_y_scroll()
                .font_family(cordis_ui_gpui::MONO_FONT)
                .text_color(color(ink.subtle, ink.subtle_alpha))
                .child(preview.to_owned()),
        )
}

#[cfg(all(test, feature = "test-support", windows))]
mod tests {
    use super::*;
    use cordis_plugin::FileKind;
    use cordis_plugin::testing::{Blank, FakeHost, FakeShelf, block_on};
    use gpui::TestAppContext;
    use std::sync::atomic::Ordering;

    #[derive(Default)]
    struct RecordedDrag(std::cell::RefCell<Vec<Vec<std::path::PathBuf>>>);

    impl gpui::Global for RecordedDrag {}

    #[gpui::test]
    fn windows_files_retints_the_focused_search_with_the_workspace(cx: &mut TestAppContext) {
        use cordis_ui_gpui::{AppTokens, Contrast, Tokens};
        let set = |ink: Ink, cx: &mut gpui::App| {
            AppTokens::set(Tokens { chrome: ink, glass: None, ..Tokens::plain(true) }, cx)
        };

        let dark = Ink { text: 0xe9f3ff, ..Ink::for_dark(true) }.over_windows_glass(0.5);
        let light = Ink { text: 0x263040, ..Ink::for_dark(false) }.over_windows_glass(0.65);
        let contrast = Ink {
            text: 0xfff271,
            contrast: Some(Contrast {
                selection: 0x214080,
                selected_text: 0xefffff,
                disabled: 0x999999,
            }),
            ..Ink::for_dark(true)
        };
        let shelf = FakeShelf::new("/files");
        shelf.put("/files", FakeShelf::entry("/files", "Report.txt", FileKind::File, 2));
        let inner =
            Arc::new(Inner::new(Arc::new(FakeHost::default()), Blank::shared(), Some(shelf)));
        block_on(inner.list("/files".into()));
        inner.begin_find();
        cx.update(|cx| set(dark, cx));
        let (view, cx) = cx.add_window_view(|_, cx| FilesView::new(Arc::clone(&inner), cx));
        cx.simulate_resize(gpui::size(px(Chrome::INSPECTOR_MIN), px(260.0)));
        cx.run_until_parked();
        cx.simulate_input("report");

        let expect = |cx: &mut gpui::VisualTestContext, ink: Ink| {
            cx.run_until_parked();
            let bounds = cx.debug_bounds("text-field").unwrap();
            cx.update(|window, cx| {
                assert_eq!(cordis_ui_gpui::panel_ink(window, cx), ink);
                let file_view = view.read(cx);
                let field = file_view.find.as_ref().unwrap().field.read(cx);
                assert_eq!(field.text(), "report");
                assert!(field.focus_handle().is_focused(window));
                let bounds = bounds.scale(window.scale_factor());
                assert!(
                    window.painted_quads().iter().any(|quad| {
                        quad.background.as_solid() == Some(gpui::rgb(ink.text).into())
                            && bounds.contains(&quad.bounds.center())
                    }),
                    "the caret should use this ink: {ink:?}"
                );
            });
        };
        expect(cx, dark);
        cx.update(|_, cx| set(light, cx));
        expect(cx, light);
        cx.update(|_, cx| set(contrast, cx));
        expect(cx, contrast);
        cx.update(|_, cx| set(dark, cx));
        expect(cx, dark);
    }

    #[gpui::test]
    fn windows_files_distinguishes_empty_hidden_unmatched_and_unreadable_folders(
        cx: &mut TestAppContext,
    ) {
        let shelf = FakeShelf::new("/empty");
        shelf.put("/hidden", FakeShelf::entry("/hidden", ".notes", FileKind::File, 2));
        shelf.put("/files", FakeShelf::entry("/files", "Report.txt", FileKind::File, 2));
        let inner =
            Arc::new(Inner::new(Arc::new(FakeHost::default()), Blank::shared(), Some(shelf)));
        inner.shown(true);
        let (view, cx) = cx.add_window_view(|_, cx| FilesView::new(Arc::clone(&inner), cx));
        cx.simulate_resize(gpui::size(px(Chrome::INSPECTOR_MIN), px(260.0)));
        let redraw = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
            cx.run_until_parked();
        };
        redraw(cx);
        assert!(cx.debug_bounds("files-loading").is_some());
        assert!(cx.debug_bounds("files-empty").is_none());
        block_on(inner.list("/empty".into()));
        redraw(cx);
        assert!(cx.debug_bounds("files-loading").is_none());
        assert!(cx.debug_bounds("files-empty").is_some());

        block_on(inner.list("/hidden".into()));
        redraw(cx);
        assert!(cx.debug_bounds("files-only-hidden").is_some());
        assert!(cx.debug_bounds("files-empty").is_none());
        inner.toggle_hidden();
        redraw(cx);
        assert!(cx.debug_bounds("files-only-hidden").is_none());
        assert!(cx.debug_bounds("files-row-0").is_some());

        block_on(inner.list("/files".into()));
        inner.begin_find();
        redraw(cx);
        cx.simulate_input("missing");
        redraw(cx);
        assert!(cx.debug_bounds("files-no-matches").is_some());
        cx.simulate_keystrokes("enter");
        redraw(cx);
        assert_eq!(inner.face().query.as_deref(), Some("missing"));
        cx.update(|window, cx| {
            let field = &view.read(cx).find.as_ref().unwrap().field;
            assert!(field.read(cx).focus_handle().is_focused(window));
        });

        inner.close_find();
        block_on(inner.list("/unreadable".into()));
        redraw(cx);
        assert!(cx.debug_bounds("files-read-warning").is_some());
        assert!(cx.debug_bounds("files-empty").is_none());
        assert!(cx.debug_bounds("files-no-matches").is_none());
        assert!(cx.debug_bounds("files-loading").is_none());
    }

    #[gpui::test]
    fn deep_file_names_stay_inside_the_column_and_remain_selectable(cx: &mut TestAppContext) {
        let shelf = FakeShelf::new("/files");
        let mut parent = "/files".to_owned();
        let mut folders = Vec::new();
        for index in 0..14 {
            let folder =
                FakeShelf::entry(&parent, &format!("Folder {index:02}"), FileKind::Directory, 0);
            let path = folder.path.clone();
            shelf.put(&parent, folder);
            folders.push(path.clone());
            parent = path;
        }
        let name = "Long release candidate comparison workbook.xlsx";
        shelf.put(&parent, FakeShelf::entry(&parent, name, FileKind::File, 2));
        let inner =
            Arc::new(Inner::new(Arc::new(FakeHost::default()), Blank::shared(), Some(shelf)));
        block_on(inner.list("/files".into()));
        for folder in folders {
            block_on(inner.toggle_folder(folder));
        }
        let (view, cx) = cx.add_window_view(|_, cx| FilesView::new(Arc::clone(&inner), cx));
        for width in [Chrome::INSPECTOR_MIN, Chrome::INSPECTOR_IDEAL] {
            cx.simulate_resize(gpui::size(px(width), px(430.0)));
            cx.run_until_parked();
            let row = cx.debug_bounds("files-row-14").unwrap();
            let label = cx.debug_bounds("files-name-14").unwrap();
            assert!(label.size.width >= px(width / 2.0), "{label:?} in {row:?}");
            assert!(
                label.right() <= row.right() && row.right() <= px(width),
                "{label:?} in {row:?}"
            );
            cx.simulate_click(label.center(), Modifiers::none());
            assert_eq!(inner.selected().unwrap().name, name);
        }
        cx.simulate_keystrokes("f2");
        cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked();
        let editor = cx.debug_bounds("text-field").unwrap();
        let row = cx.debug_bounds("files-row-14").unwrap();
        assert!(editor.size.width >= row.size.width / 2.0);
        cx.update(|window, cx| {
            let (_, editing) = view.read(cx).rename.as_ref().unwrap();
            assert!(editing.field.read(cx).focus_handle().is_focused(window));
        });
    }

    #[gpui::test]
    fn a_long_transfer_queue_leaves_room_for_files_and_can_scroll_to_its_last_action(
        cx: &mut TestAppContext,
    ) {
        use cordis_plugin::TransferError;
        use cordis_plugin_files_core::transfers::Direction;

        let shelf = FakeShelf::new("/files");
        shelf.put("/files", FakeShelf::entry("/files", "Report.txt", FileKind::File, 2));
        let inner =
            Arc::new(Inner::new(Arc::new(FakeHost::default()), Blank::shared(), Some(shelf)));
        block_on(inner.list("/files".into()));
        for index in 0..18 {
            let name = format!("Archive generated by the nightly build for project {index:02}.zip");
            let result = block_on(inner.transfer::<()>(&name, Direction::Down, 10, None, |_| {
                Box::pin(async {
                    Err(TransferError::Failed("The destination is read-only.".into()))
                })
            }));
            assert!(result.is_err());
        }
        cordis_plugin_files_core::model::lock(&inner.state).preview =
            Some("Read-only preview contents\n".repeat(40));
        let (_, cx) = cx.add_window_view(|_, cx| FilesView::new(Arc::clone(&inner), cx));
        cx.simulate_resize(gpui::size(px(Chrome::INSPECTOR_MIN), px(260.0)));
        cx.run_until_parked();

        let transfers = cx.debug_bounds("files-transfers").unwrap();
        assert!(
            transfers.size.height < px(100.0) && transfers.bottom() <= px(260.5),
            "{transfers:?}"
        );
        let file = cx.debug_bounds("files-row-0").unwrap();
        assert!(file.bottom() < transfers.top(), "{file:?} above {transfers:?}");
        cx.simulate_click(file.center(), Modifiers::none());
        assert_eq!(inner.selected().unwrap().name, "Report.txt");

        cx.simulate_event(gpui::ScrollEvent {
            position: transfers.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-1000.0))),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.run_until_parked();
        let dismiss = cx.debug_bounds("files-transfer-17").unwrap();
        assert!(
            dismiss.top() >= transfers.top() - px(0.5)
                && dismiss.bottom() <= transfers.bottom() + px(0.5),
            "{dismiss:?} in {transfers:?}"
        );
        cx.simulate_click(dismiss.center(), Modifiers::none());
        let rows = inner.transfers.rows();
        assert_eq!(rows.len(), 17);
        assert!(rows.iter().all(|row| row.id != 17));
    }

    #[gpui::test]
    fn a_local_multi_selection_hands_off_to_windows_when_the_pointer_leaves(
        cx: &mut TestAppContext,
    ) {
        use cordis_plugin_draw::WindowsFileDrag;
        use std::path::PathBuf;

        cx.update(|cx| {
            cx.set_global(RecordedDrag::default());
            cx.set_global(WindowsFileDrag(|_, cx, paths| {
                cx.global::<RecordedDrag>().0.borrow_mut().push(paths);
            }));
        });
        let path = "C:/files";
        let shelf = FakeShelf::new(path);
        shelf.local.store(true, Ordering::SeqCst);
        shelf.put(path, FakeShelf::entry(path, "folder", FileKind::Directory, 0));
        shelf.put(path, FakeShelf::entry(path, "note.txt", FileKind::File, 2));
        let host = Arc::new(FakeHost::default());
        let inner = Arc::new(Inner::new(host, Blank::shared(), Some(shelf)));
        block_on(inner.list(path.into()));
        let (_, cx) = cx.add_window_view(|_, cx| FilesView::new(inner, cx));
        cx.simulate_resize(gpui::size(px(300.0), px(260.0)));
        cx.run_until_parked();
        let folder = cx.debug_bounds("files-row-0").unwrap().center();
        let note = cx.debug_bounds("files-row-1").unwrap().center();
        let none = Modifiers::none();
        cx.simulate_click(folder, none);
        cx.simulate_click(note, Modifiers { control: true, ..none });
        cx.simulate_mouse_down(note, MouseButton::Left, none);
        cx.simulate_mouse_move(
            note + gpui::point(px(20.0), px(0.0)),
            Some(MouseButton::Left),
            none,
        );
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(cx.has_active_drag());
            assert!(cx.global::<RecordedDrag>().0.borrow().is_empty());
        });
        cx.simulate_mouse_move(gpui::point(px(-12.0), note.y), Some(MouseButton::Left), none);
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(!cx.has_active_drag());
            assert_eq!(
                *cx.global::<RecordedDrag>().0.borrow(),
                [vec![PathBuf::from("C:/files/folder"), PathBuf::from("C:/files/note.txt")]]
            );
        });
    }

    #[gpui::test]
    fn windows_rows_select_with_control_and_rename_with_f2(cx: &mut TestAppContext) {
        let path = "/files";
        let shelf = FakeShelf::new(path);
        shelf.put(path, FakeShelf::entry(path, "folder", FileKind::Directory, 0));
        shelf.put(path, FakeShelf::entry(path, "note.txt", FileKind::File, 2));
        let host = Arc::new(FakeHost::default());
        let surface = Blank::shared();
        let inner = Arc::new(Inner::new(host.clone(), surface, Some(shelf)));
        block_on(inner.list("/files/folder".into()));
        block_on(inner.list(path.into()));
        let (_, cx) = cx.add_window_view(|_, cx| FilesView::new(inner.clone(), cx));
        cx.simulate_resize(gpui::size(px(300.0), px(260.0)));
        cx.run_until_parked();
        let folder = cx.debug_bounds("files-row-0").unwrap().center();
        let note = cx.debug_bounds("files-row-1").unwrap().center();

        cx.simulate_click(folder, Modifiers::none());
        assert_eq!(inner.chosen().len(), 1);
        assert_eq!(host.spawned.load(Ordering::SeqCst), 0);
        cx.simulate_click(note, Modifiers { control: true, ..Modifiers::none() });
        assert_eq!(inner.chosen().len(), 2);
        cx.simulate_keystrokes("ctrl-c");
        assert_eq!(*host.copied.lock().unwrap(), ["/files/folder\n/files/note.txt"]);

        cx.simulate_keystrokes("backspace");
        assert!(!inner.face().can_go_back);
        assert_eq!(host.spawned.load(Ordering::SeqCst), 1);
        cx.simulate_click(note, Modifiers::none());
        cx.simulate_keystrokes("enter");
        assert_eq!(host.spawned.load(Ordering::SeqCst), 2);
        assert!(inner.face().renaming.is_none());
        cx.simulate_keystrokes("f2");
        assert_eq!(inner.face().renaming.as_deref(), Some("/files/note.txt"));
    }

    #[gpui::test]
    fn windows_navigation_keeps_the_selected_file_visible_in_the_list_and_in_find(
        cx: &mut TestAppContext,
    ) {
        let path = "/files";
        let shelf = FakeShelf::new(path);
        shelf.put(path, FakeShelf::entry(path, "notes.txt", FileKind::File, 2));
        for index in 0..32 {
            let name = format!("report-{index:02}.txt");
            shelf.put(path, FakeShelf::entry(path, &name, FileKind::File, 2));
        }
        let inner =
            Arc::new(Inner::new(Arc::new(FakeHost::default()), Blank::shared(), Some(shelf)));
        block_on(inner.list(path.into()));
        let (view, cx) = cx.add_window_view(|_, cx| FilesView::new(inner.clone(), cx));
        cx.simulate_resize(gpui::size(px(300.0), px(260.0)));
        cx.run_until_parked();

        let viewport = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| view.read(cx).scroll.0.borrow().base_handle.bounds())
        };
        let assert_visible = |cx: &mut gpui::VisualTestContext, index| {
            cx.run_until_parked();
            let selector = format!("files-row-{index}").leak();
            let row = cx.debug_bounds(selector).expect("rendered file row");
            let list = viewport(cx);
            assert!(row.top() >= list.top() - px(0.5) && row.bottom() <= list.bottom() + px(0.5));
        };
        let page = (f32::from(viewport(cx).size.height) / list::ROW_HEIGHT) as usize;
        assert!(page > 1 && page < 31);

        let first = cx.debug_bounds("files-row-0").unwrap().center();
        cx.simulate_click(first, Modifiers::none());
        cx.simulate_keystrokes("pagedown");
        assert_eq!(inner.selected().unwrap().name, format!("report-{:02}.txt", page - 1));
        assert_visible(cx, page);

        cx.simulate_keystrokes("end shift-up shift-up");
        assert_eq!(
            inner.chosen().into_iter().map(|file| file.name).collect::<Vec<_>>(),
            ["report-29.txt", "report-30.txt", "report-31.txt"]
        );
        assert_eq!(inner.selected().unwrap().name, "report-29.txt");
        assert_visible(cx, 30);
        cx.simulate_keystrokes("home");
        assert_eq!(inner.selected().unwrap().name, "notes.txt");
        assert_eq!(inner.chosen().len(), 1);
        assert_visible(cx, 0);

        cx.simulate_keystrokes("ctrl-f");
        cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked();
        cx.simulate_input("report-");
        cx.simulate_keystrokes("pagedown");
        assert_eq!(inner.selected().unwrap().name, format!("report-{page:02}.txt"));
        assert_visible(cx, page);
        cx.update(|window, cx| {
            let files = view.read(cx);
            assert!(files.find.as_ref().unwrap().field.read(cx).focus_handle().is_focused(window));
        });
    }

    #[gpui::test]
    fn windows_context_and_rename_reveal_the_selected_file_even_after_scrolling_away(
        cx: &mut TestAppContext,
    ) {
        use cordis_plugin::MenuItem;

        let path = "/files";
        let shelf = FakeShelf::new(path);
        for index in 0..28 {
            let name = format!("note-{index:02}.txt");
            shelf.put(path, FakeShelf::entry(path, &name, FileKind::File, 2));
        }
        let host = Arc::new(FakeHost::default());
        let inner = Arc::new(Inner::new(host.clone(), Blank::shared(), Some(shelf)));
        block_on(inner.list(path.into()));
        let (view, cx) = cx.add_window_view(|_, cx| FilesView::new(inner.clone(), cx));
        cx.simulate_resize(gpui::size(px(300.0), px(260.0)));
        cx.run_until_parked();

        cx.update(|window, cx| {
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("menu");
        assert!(host.menus.lock().unwrap().is_empty());

        let first = cx.debug_bounds("files-row-0").unwrap();
        cx.simulate_click(first.center(), Modifiers::none());
        let scroll_away = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                view.update(cx, |view, cx| {
                    view.scroll.scroll_to_item(27, gpui::ScrollStrategy::Bottom);
                    cx.notify();
                })
            });
            cx.run_until_parked();
            assert!(cx.debug_bounds("files-row-0").is_none());
        };
        scroll_away(cx);
        cx.simulate_keystrokes("shift-f10");
        cx.run_until_parked();
        assert_eq!(inner.selected().unwrap().name, "note-00.txt");
        let revealed = cx.debug_bounds("files-row-0").unwrap();
        let positions = host.menu_positions.lock().unwrap();
        let &[(x, y)] = positions.as_slice() else { panic!("expected one positioned menu") };
        assert!(px(x) >= revealed.left() && px(x) < revealed.right());
        assert!((px(y) - revealed.bottom()).abs() <= px(0.5));
        drop(positions);
        assert!(host.menus.lock().unwrap()[0].contains(&MenuItem::item("Rename")));

        cx.simulate_keystrokes("shift-down menu");
        assert_eq!(inner.chosen().len(), 2);
        assert!(!host.menus.lock().unwrap()[1].contains(&MenuItem::item("Rename")));

        cx.simulate_keystrokes("home");
        scroll_away(cx);
        cx.simulate_keystrokes("f2");
        cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked();
        assert!(cx.debug_bounds("files-row-0").is_some());
        cx.update(|window, cx| {
            let (path, editing) = view.read(cx).rename.as_ref().expect("active rename");
            assert_eq!(path, "/files/note-00.txt");
            assert!(editing.field.read(cx).focus_handle().is_focused(window));
        });
        cx.simulate_keystrokes("escape");
        assert!(inner.face().renaming.is_none());
    }
}
