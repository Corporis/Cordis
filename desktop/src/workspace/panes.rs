//! Terminals opening, splitting, closing and being selected.

use std::sync::Arc;

use gpui::{Context, Window};
use tether_desktop::quick::TerminalAppearance;
use tether_desktop::split::{Direction, PaneId};
use tether_desktop::workspaces::WorkspaceId;
use tether_ffi::{Session, open_local};

use super::Desktop;
use crate::hosting::Stage;
use crate::pane::Pane;
use crate::platform::TerminalLayer;

impl Desktop {
    /// A terminal on the current host: a new tab (`⌘T`), or into `page` (`⌘N`).
    pub(crate) fn open(
        &mut self,
        page: Option<WorkspaceId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A host that left the library opens nothing.
        let Some(host) = self.listed_current() else { return };
        if !host.is_local() {
            self.open_remote(host, page, window, cx);
            return;
        }
        let id = self.new_terminal_id();
        self.host_of.insert(id, host.id);
        self.workspaces = self.workspaces.adopting(id, page);
        self.start_shell(id, window, cx);
    }

    /// `⌘\` and `⇧⌘\`: a new terminal beside the selected one.
    pub(crate) fn split(
        &mut self,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(beside) = self.shown() else { return };
        let Some(host) = self.listed_current() else { return };
        let id = self.new_terminal_id();
        self.host_of.insert(id, host.id.clone());
        self.workspaces = self.workspaces.splitting(beside, id, direction);
        if host.is_local() {
            self.start_shell(id, window, cx);
        } else {
            self.split_remote(id, beside, window, cx);
        }
    }

    pub(crate) fn new_terminal_id(&mut self) -> PaneId {
        self.next_pane += 1;
        let id = PaneId(self.next_pane);
        self.serials.insert(id, format!("Terminal {}", self.next_pane));
        id
    }

    pub(crate) fn start_shell(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.stages.insert(id, Stage::Connecting);
        let launch = self.history_launch(id);
        let layer = match TerminalLayer::attach(window) {
            Ok(layer) => layer,
            Err(error) => {
                eprintln!("tether-desktop: {error}");
                self.stages.insert(id, Stage::Down(error.clone()));
                self.sync(cx);
                self.notice("Could Not Open Terminal", &error, window);
                return;
            }
        };
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.runtime.spawn(async move {
            let _ = sender.send(open_local(crate::connect::shell(launch, true)).await);
        });
        cx.spawn_in(window, async move |this, cx| {
            let opened = receiver.await;
            let _ = this.update_in(cx, |this, window, cx| match opened {
                Ok(Ok(session)) => this.attach(id, session, layer, cx),
                failure => {
                    if this.workspaces.containing(id).is_some() {
                        let message = match failure {
                            Ok(Err(error)) => error.to_string(),
                            _ => "The shell could not be started.".to_owned(),
                        };
                        this.stages.insert(id, Stage::Down(message.clone()));
                        this.sync(cx);
                        this.notice("Could Not Open Terminal", &message, window);
                    }
                }
            });
        })
        .detach();
        self.sync(cx);
    }

    pub(crate) fn attach(
        &mut self,
        id: PaneId,
        session: Arc<Session>,
        layer: TerminalLayer,
        cx: &mut Context<Self>,
    ) {
        if self.workspaces.containing(id).is_none() {
            session.close();
            return;
        }
        self.stages.insert(id, Stage::Connected);
        let (sender, mut receiver) = tokio::sync::watch::channel(());
        let watched = session.clone();
        let stopped = session.clone();
        self.runtime.spawn(async move {
            while watched.await_change().await {
                if sender.send(()).is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while receiver.changed().await.is_ok() {
                // A single pending wake covers every session change so far.
                if this.update(cx, |this, cx| this.redraw(id, cx)).is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| this.stopped(id, &stopped, cx));
        })
        .detach();
        let mut pane = Pane::new(session, layer, self.ink(cx).accent, self.appearance);
        pane.refresh_labels();
        self.panes.insert(id, pane);
        self.attach_plugins(id);
        self.sync(cx);
    }

    fn redraw(&mut self, id: PaneId, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get_mut(&id) else { return };
        // A program's copy (`OSC 52`) arrives on the wake that carried it.
        if let Some(copied) = pane.take_copy() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied));
        }
        let cursor = pane.cursor();
        let renamed = pane.refresh_labels();
        pane.draw();
        if renamed {
            self.sync(cx);
        } else if pane.cursor() != cursor {
            cx.notify();
        }
    }

    pub(crate) fn select(&mut self, id: PaneId, cx: &mut Context<Self>) {
        self.workspaces = self.workspaces.selecting(id);
        self.sync(cx);
    }

    pub(crate) fn resize_split(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        self.workspaces = self.workspaces.with_fraction(drag.page, &drag.path, fraction);
        cx.notify();
    }

    /// One terminal goes, and its split folds. Asked first: `request_close`.
    pub(crate) fn close_terminal(&mut self, id: PaneId) {
        self.remember_terminal(id);
        // The strip is the current host's: the selection stays in it.
        self.workspaces = self
            .workspaces
            .closing_among(id, |other| self.host_of.get(&other) == Some(&self.current));
        self.forget(id);
    }

    /// A tab and every terminal in it. Asked first: `request_close_tab`.
    pub(crate) fn close_page(&mut self, page: WorkspaceId) {
        self.remember_page(page);
        let (workspaces, gone) = self
            .workspaces
            .closing_page_among(page, |other| self.host_of.get(&other) == Some(&self.current));
        self.workspaces = workspaces;
        for id in gone {
            self.forget(id);
        }
    }

    fn forget(&mut self, id: PaneId) {
        self.detach_plugins(id);
        if let Some(mut pane) = self.panes.remove(&id) {
            pane.close();
        }
        self.stages.remove(&id);
        self.host_of.remove(&id);
        self.last_by_host.retain(|_, last| *last != id);
        self.serials.remove(&id);
        self.pinned.remove(&id);
        self.renaming = self.renaming.filter(|renamed| *renamed != super::Renaming::Terminal(id));
        self.titles.remove(&id);
        self.history.panes.remove(&id);
        self.handoff_plugins.remove(&id);
    }

    pub(crate) fn set_terminal_appearance(
        &mut self,
        appearance: TerminalAppearance,
        cx: &mut Context<Self>,
    ) {
        self.appearance = appearance;
        // The bars go clear over glass, by the decision the terminal makes.
        let opacity = crate::pane::glass(appearance);
        let glass = opacity.is_some();
        self.plugins.panel.update(cx, |view, cx| {
            view.glass = glass;
            cx.notify();
        });
        self.chrome.update(cx, |view, cx| {
            view.glass = glass;
            view.glass_opacity = opacity.unwrap_or(1.0);
            view.workspace.placement = if appearance.vertical_tabs {
                tether_ui::Placement::Vertical
            } else {
                tether_ui::Placement::Horizontal
            };
            cx.notify();
        });
        for pane in self.panes.values_mut() {
            pane.set_appearance(appearance);
        }
        cx.notify();
    }
}
