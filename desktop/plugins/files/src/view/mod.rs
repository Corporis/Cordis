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
use cordis_ui_gpui::{Ink, TextField};
use gpui::{
    App, Context, Entity, FocusHandle, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    PathPromptOptions, Render, SharedString, Styled, Subscription, Window, div, prelude::*, px,
};

use cordis_plugin_files_core::model::{Ask, Inner};

pub(crate) fn color(rgb: u32, alpha: f32) -> gpui::Rgba {
    gpui::rgb(rgb).opacity(alpha)
}

pub(crate) fn canvas(inner: Arc<Inner>) -> Canvas {
    Canvas::new(move |cx| {
        let view = cx.new(|cx| FilesView {
            inner: Arc::clone(&inner),
            focus: cx.focus_handle(),
            rename: None,
            find: None,
            find_ticket: 0,
        });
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
}

impl Render for FilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ink = Ink::for_appearance(window.appearance());
        let face = self.inner.face();
        let symbols = cordis_ui_gpui::panel_symbols(cx);
        // A field takes the keyboard as it opens: not while this draws.
        if self.fields_stale(&face) {
            cx.defer_in(window, |this, window, cx| this.sync_fields(window, cx));
        }
        if face.asking {
            cx.defer_in(window, |this, _, cx| this.ask(cx));
        }
        let focus = self.focus.clone();
        div()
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
            .text_size(px(Chrome::DETAIL))
            .can_drop(|value, _, _| value.is::<gpui::ExternalPaths>())
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, _| {
                let sources = paths.paths().iter().map(|path| path.display().to_string()).collect();
                this.inner.receive(sources);
            }))
            .child(header::toolbar(&self.inner, &face, ink, symbols.as_deref(), cx))
            .child(hairline(ink))
            .child(header::middle(
                &self.inner,
                &face,
                self.find.as_ref().map(|find| &find.field),
                ink,
            ))
            .child(hairline(ink))
            .children(face.editing_problem.as_ref().map(|problem| warning(problem, ink)))
            .children(face.problem.as_ref().map(|problem| warning(problem, ink)))
            .child(list::body(&self.inner, &face, self.renaming(), &self.focus, ink))
            .children(face.preview.as_ref().map(|preview| preview_pane(preview, ink)))
            .child(list::transfers(&self.inner, ink))
    }
}

impl FilesView {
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
        let (command, control) = (keys.modifiers.platform, keys.modifiers.control);
        let inner = &self.inner;
        match keys.key.as_str() {
            "up" if command => inner.go_up(),
            "down" if command => inner.open_selected(),
            "up" => inner.move_selection(-1),
            "down" => inner.move_selection(1),
            "left" => inner.go_up(),
            "right" => inner.descend(),
            "space" => inner.toggle_look(),
            "enter" => match inner.chosen().as_slice() {
                [entry] => inner.begin_rename(&entry.path),
                _ => return,
            },
            "backspace" | "delete" => inner.request_delete(),
            "f" if control || command => inner.begin_find(),
            "c" if command => {
                if !inner.copy_chosen() {
                    return;
                }
            }
            "escape" if self.find.is_some() => inner.close_find(),
            _ => return,
        }
        cx.stop_propagation();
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

fn warning(problem: &str, ink: Ink) -> gpui::Div {
    div().p(px(Chrome::SPACE_INLINE)).text_color(color(ink.warning, 1.0)).child(problem.to_owned())
}

/// The bytes of a short file, where there is no previewer.
fn preview_pane(preview: &str, ink: Ink) -> gpui::Div {
    div().flex().flex_col().max_h(px(160.0)).child(hairline(ink)).child(
        div()
            .id("files-preview")
            .flex_1()
            .p(px(Chrome::SPACE_INLINE))
            .overflow_y_scroll()
            .font_family("SF Mono")
            .text_color(color(ink.subtle, ink.subtle_alpha))
            .child(preview.to_owned()),
    )
}
