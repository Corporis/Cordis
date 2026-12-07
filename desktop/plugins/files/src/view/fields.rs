//! The two fields the browser opens: a row's new name, and find.

use cordis_plugin::text;
use cordis_ui_gpui::{FieldEvent, FormStyle, Ink, TextField};
use gpui::{AppContext as _, Context, Window};

use super::{Editing, FilesView};
use cordis_plugin_files_core::model::{Face, lock};

impl FilesView {
    /// Whether the fields on screen are not the ones the browser asks for.
    pub(super) fn fields_stale(&self, face: &Face) -> bool {
        self.rename.as_ref().map(|(path, _)| path.as_str()) != face.renaming.as_deref()
            || self.find.is_some() != face.query.is_some()
            || (face.query.is_some() && self.find_ticket != face.find_ticket)
    }

    pub(super) fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ink = cordis_ui_gpui::panel_ink(window, cx);
        let face = self.inner.face();
        self.sync_rename(&face, ink, window, cx);
        self.sync_find(&face, ink, window, cx);
        cx.notify();
    }

    /// A rename opens a field on its row, focused with the name selected.
    /// Return or leaving it renames; Escape leaves the name as it was.
    fn sync_rename(&mut self, face: &Face, ink: Ink, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = face.renaming.as_deref();
        if self.rename.as_ref().map(|(path, _)| path.as_str()) == wanted {
            return;
        }
        let was_renaming = self.rename.take().is_some();
        let Some(path) = wanted.map(str::to_owned) else {
            if was_renaming {
                window.focus(&self.focus, cx);
            }
            return;
        };
        #[cfg(windows)]
        {
            let Some(index) = self.inner.listed_index(&path) else {
                self.inner.end_rename();
                return;
            };
            self.reveal_row(index, cx);
        }
        let name = lock(&self.inner.state)
            .entry(&path)
            .map(|entry| text::display(&entry.name))
            .unwrap_or_default();
        let field = cx.new(|cx| {
            TextField::new(&name, ink.text, ink.accent, window, cx).with_contrast(ink.contrast)
        });
        let renamed = path.clone();
        let events = cx.subscribe(&field, move |this, _, event: &FieldEvent, _| match event {
            FieldEvent::Submit(name) => this.inner.rename(renamed.clone(), name.clone()),
            FieldEvent::Cancel => this.inner.end_rename(),
            FieldEvent::Changed(_) => {}
        });
        self.rename = Some((path, Editing { field, _events: events }));
    }

    /// Find opens over the path and takes the keyboard each time it is
    /// asked for; closing it gives the keyboard back to the list.
    fn sync_find(&mut self, face: &Face, ink: Ink, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = face.query.as_deref() else {
            if self.find.take().is_some() {
                window.focus(&self.focus, cx);
            }
            return;
        };
        if self.find.is_none() {
            let style = FormStyle {
                placeholder: if cfg!(windows) { "Find files…".into() } else { String::new() },
                secure: false,
                subtle: ink.subtle,
                subtle_alpha: ink.subtle_alpha,
                leading: true,
            };
            let field = cx.new(|cx| {
                TextField::form(query, style, ink.text, ink.accent, cx)
                    .with_contrast(ink.contrast)
                    .with_focused_placeholder(cfg!(windows))
            });
            let events = cx.subscribe(&field, |this, _, event: &FieldEvent, _| match event {
                FieldEvent::Changed(text) => this.inner.set_query(text),
                FieldEvent::Submit(_) => this.inner.commit_find(),
                FieldEvent::Cancel => this.inner.close_find(),
            });
            self.find = Some(Editing { field, _events: events });
        }
        if self.find_ticket != face.find_ticket {
            self.find_ticket = face.find_ticket;
            if let Some(find) = &self.find {
                let handle = find.field.read(cx).focus_handle().clone();
                window.focus(&handle, cx);
            }
        }
    }
}
