//! What the chrome's gestures ask of the window: a chip dragged to a new
//! place or onto a terminal, a column's edge, a double click on the
//! titlebar, a plugin's note. And the host named on the command line.

use std::time::Duration;

use cordis_desktop_core::split::PaneId;
use cordis_desktop_core::workspaces::drop_side;
use cordis_ui::{Kind, Side};
use cordis_ui_gpui::{ChromeEvent, Note};
use gpui::{Context, Window};

use super::Desktop;
use crate::platform;

/// How long `--open NAME` waits for a library sync to bring that host.
const OPEN_WAIT: Duration = Duration::from_secs(10);
/// What a note keeps of a plugin's words (`PluginAPI.notify`).
const NOTE_TITLE: usize = 120;
const NOTE_BODY: usize = 240;
const NOTE_SOURCE: usize = 80;

impl Desktop {
    #[cfg(windows)]
    pub(super) fn open_tabs_menu(
        &self,
        button: cordis_ui::Rect,
        placement: cordis_ui::Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use cordis_desktop_core::tab_menu::Entry;

        let above = placement == cordis_ui::Placement::Vertical;
        let anchor = crate::choice_menu::Anchor::button(button, above);
        let ids = self.strip();
        let entries: Vec<_> = self
            .chrome
            .read(cx)
            .tabs
            .iter()
            .take(ids.len())
            .enumerate()
            .map(|(choice, tab)| Entry::Item {
                title: tab.title.replace(['\r', '\n', '\t'], " "),
                enabled: true,
                checked: tab.selected,
                choice,
            })
            .collect();
        let reply = anchor.show(&entries, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(&id) = reply.await.ok().and_then(|choice| ids.get(choice)) else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.strip().contains(&id) {
                    window.focus(&this.focus, cx);
                    this.select(id, cx);
                }
            });
        })
        .detach();
    }

    /// The chrome's drags, edges and notes.
    pub(super) fn chrome_gesture(
        &mut self,
        event: ChromeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ChromeEvent::Reorder { from, to, before } => self.reorder(from, to, before),
            ChromeEvent::DropOnCanvas { from, x, y } => self.drop_on_canvas(from, x, y, cx),
            ChromeEvent::ColumnWidth { side, width } => self.set_column_width(side, width, cx),
            ChromeEvent::TitlebarDoubleClick => platform::titlebar_double_click(window),
            ChromeEvent::OpenNote(plugin, activation) => {
                self.open_notice(&plugin, activation.as_deref(), cx)
            }
            // The window takes the keyboard back; `chrome_event` does that.
            _ => {}
        }
    }

    /// Two chips on this host, both in the strip.
    fn dragged_pair(&self, from: usize, to: PaneId) -> Option<PaneId> {
        let dragged = *self.strip().get(from)?;
        (self.terminals.host(dragged) == self.terminals.host(to)).then_some(dragged)
    }

    /// `TabSet.reorder`: same host only.
    fn reorder(&mut self, from: usize, to: usize, before: bool) {
        let Some(target) = self.strip().get(to).copied() else { return };
        if let Some(dragged) = self.dragged_pair(from, target) {
            self.workspaces = self.workspaces.reordering(dragged, target, before);
        }
    }

    /// `TabSet.place`: the chip joins the terminal under the drop, on the
    /// side of it the drop was on.
    fn drop_on_canvas(&mut self, from: usize, x: f32, y: f32, cx: &mut Context<Self>) {
        let chrome = self.chrome.read(cx);
        let frame = cordis_ui::layout(&chrome.workspace, &chrome.tabs);
        let Some(hole) = frame.region(Kind::Terminal) else { return };
        let Some(page) = self.shown().and_then(|id| self.workspaces.containing(id)) else { return };
        let panes = page.visible().layout(hole).panes;
        let Some((target, rect)) = panes.into_iter().find(|(_, rect)| rect.contains(x, y)) else {
            return;
        };
        let Some(edge) = drop_side(x - rect.x, y - rect.y, rect.width, rect.height) else { return };
        if let Some(dragged) = self.dragged_pair(from, target) {
            self.workspaces = self.workspaces.placing(dragged, target, edge);
        }
    }

    /// A column's edge was dragged: laid out at once, and kept (`SideColumn`).
    fn set_column_width(&mut self, side: Side, width: f32, cx: &mut Context<Self>) {
        self.chrome.update(cx, |view, cx| {
            match side {
                Side::Leading => view.workspace.tab_sidebar_width = width,
                Side::Trailing => view.workspace.inspector_width = width,
            }
            cx.notify();
        });
        platform::keep_column_width(side, width);
    }

    /// The widths the columns were left at last. The layout keeps each in
    /// its range.
    pub(super) fn restore_column_widths(&self, cx: &mut Context<Self>) {
        let leading = platform::column_width(Side::Leading);
        let trailing = platform::column_width(Side::Trailing);
        self.chrome.update(cx, |view, _| {
            if let Some(width) = leading {
                view.workspace.tab_sidebar_width = width;
            }
            if let Some(width) = trailing {
                view.workspace.inspector_width = width;
            }
        });
    }

    /// A plugin's note, in the window's stack beside the system's banner.
    pub(crate) fn post_note(
        &mut self,
        plugin: &str,
        notice: cordis_plugin::Notice,
        cx: &mut Context<Self>,
    ) {
        let cut = |text: &str, most: usize| text.chars().take(most).collect::<String>();
        let source = self.plugins.registry.find(plugin).map(|p| p.metadata().name);
        let note = Note {
            source: cut(&source.unwrap_or_default(), NOTE_SOURCE),
            title: cut(&notice.title, NOTE_TITLE),
            body: cut(&notice.body, NOTE_BODY),
            plugin: plugin.to_owned(),
            activation: notice.activation,
        };
        self.chrome.update(cx, |view, cx| view.post_note(note, cx));
    }

    /// `--open NAME`: the saved host by that name or address, opened the way
    /// a click opens it (`openHostNamedOnCommandLine`). `true` when it was.
    pub(super) fn open_named_host(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((name, _)) = &self.open_at_launch else { return false };
        let wanted = name.to_lowercase();
        let Some(id) = self
            .hosts
            .iter()
            .find(|host| {
                host.label.to_lowercase() == wanted || host.hostname.to_lowercase() == wanted
            })
            .map(|host| host.id.clone())
        else {
            return false;
        };
        self.open_at_launch = None;
        self.choose_host(&id, window, cx);
        true
    }

    /// A name this library does not have yet may be one a sync is about to
    /// bring. Asked again as the library is read; after the wait, this
    /// machine opens as it would have at launch.
    pub(super) fn open_pending_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, asked)) = &self.open_at_launch else { return };
        if asked.elapsed() < OPEN_WAIT {
            self.open_named_host(window, cx);
            return;
        }
        self.open_at_launch = None;
        let open_local = cordis_desktop_core::quick::Preferences::load().open_local;
        if open_local && crate::platform::LOCAL_SHELL && self.workspaces.pages().is_empty() {
            self.open(None, window, cx);
        }
    }
}
