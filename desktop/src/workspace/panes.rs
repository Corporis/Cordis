//! Terminals opening, splitting, closing and being selected.

use std::sync::Arc;

use cordis_core::TerminalSession;
use cordis_desktop_core::quick::TerminalAppearance;
use cordis_desktop_core::split::{Direction, PaneId};
use cordis_desktop_core::workspaces::WorkspaceId;
use cordis_view::ChildSurface;
use gpui::{Context, Window};

use super::Desktop;
use crate::hosting::Stage;

impl Desktop {
    /// A terminal on the current host: a new tab (`⌘T`), or into `page` (`⌘N`).
    pub(crate) fn open(
        &mut self,
        page: Option<WorkspaceId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_running(page, None, window, cx);
    }

    /// [`Self::open`], running `command` in the shell's place when given.
    pub(crate) fn open_running(
        &mut self,
        page: Option<WorkspaceId>,
        command: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A host that left the library opens nothing.
        let Some(host) = self.listed_current() else { return };
        // One the library cannot reach yet is not given a tab to fail in.
        if let Some(problem) = host.route_problem() {
            let title = format!("Could Not Connect to {}", host.display_name());
            self.notice(&title, &problem, window);
            return;
        }
        let id = self.terminals.create(&host.id);
        if let Some(terminal) = self.terminals.get_mut(id) {
            terminal.command = command;
        }
        self.workspaces = self.workspaces.adopting(id, page);
        self.connect_terminals(vec![id], host, window, cx);
        self.show_terminal(window, cx);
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
        let id = self.terminals.create(&host.id);
        self.workspaces = self.workspaces.splitting(beside, id, direction);
        self.connect_terminals(vec![id], host, window, cx);
    }

    pub(crate) fn start_shell(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.terminals.set_stage(id, Stage::Connecting);
        self.note_dialled(id, &cordis_desktop_core::hosts::Host::local());
        let launch = self.history_launch(id);
        let surface = match ChildSurface::attach(window) {
            Ok(surface) => surface,
            Err(error) => {
                eprintln!("cordis-desktop: {error}");
                self.terminals.set_stage(id, Stage::Down(error.clone()));
                self.sync(cx);
                self.notice("Could Not Open Terminal", &error, window);
                return;
            }
        };
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.runtime.spawn(async move {
            let _ = sender.send(crate::connect::open_shell(launch).await);
        });
        cx.spawn_in(window, async move |this, cx| {
            let opened = receiver.await;
            let _ = this.update_in(cx, |this, window, cx| match opened {
                Ok(Ok(session)) => this.attach(id, session, surface, window, cx),
                failure => {
                    if this.workspaces.containing(id).is_some() {
                        let message = match failure {
                            Ok(Err(error)) => error.to_string(),
                            _ => "The shell could not be started.".to_owned(),
                        };
                        this.terminals.set_stage(id, Stage::Down(message.clone()));
                        this.sync(cx);
                        this.notice("Could Not Open Terminal", &message, window);
                    }
                }
            });
        })
        .detach();
        self.sync(cx);
    }

    /// The session's view takes terminal `id`'s place in the layout.
    pub(crate) fn attach(
        &mut self,
        id: PaneId,
        session: Arc<TerminalSession>,
        surface: ChildSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspaces.containing(id).is_none() {
            session.close_in_place();
            return;
        }
        self.terminals.set_stage(id, Stage::Connected);
        // The command it was opened to run is running: a reconnect brings
        // back the shell, not the command again.
        if let Some(terminal) = self.terminals.get_mut(id) {
            terminal.command = None;
        }
        let mut pane = self.terminal_pane(id, Arc::clone(&session), surface, window, cx);
        pane.refresh_labels();
        // A reconnect: the screen kept while it dialled is let go.
        if let Some(previous) = self.terminals.attach(id, pane) {
            previous.close();
        }
        self.attach_plugins(id);
        // Discover the remote shell while it can still be distinguished from
        // the next tab opened on the same connection.
        self.ask_shell_tty(id, &session);
        self.sync(cx);
    }

    pub(crate) fn select(&mut self, id: PaneId, cx: &mut Context<Self>) {
        self.workspaces = self.workspaces.selecting(id);
        self.sync(cx);
    }

    pub(crate) fn resize_split(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else { return };
        #[cfg(windows)]
        {
            drag.moved = true;
        }
        self.workspaces = self.workspaces.with_fraction(drag.page, &drag.path, fraction);
        cx.notify();
    }

    /// One terminal goes, and its split folds, kept for Restore Tab.
    /// Asked first: `request_close`.
    pub(crate) fn close_terminal(&mut self, id: PaneId) {
        self.remember_terminal(id);
        self.discard_terminal(id);
    }

    /// One terminal goes with its session, and nothing is kept of it.
    pub(crate) fn discard_terminal(&mut self, id: PaneId) {
        // The strip is the current host's: the selection stays in it.
        self.workspaces = self
            .workspaces
            .closing_among(id, |other| self.terminals.host(other) == Some(self.current.as_str()));
        self.forget(id);
    }

    /// A tab and every terminal in it. Asked first: `request_close_tab`.
    pub(crate) fn close_page(&mut self, page: WorkspaceId) {
        self.remember_page(page);
        let (workspaces, gone) = self.workspaces.closing_page_among(page, |other| {
            self.terminals.host(other) == Some(self.current.as_str())
        });
        self.workspaces = workspaces;
        for id in gone {
            self.forget(id);
        }
    }

    /// The one place a terminal's state goes: everything the window keeps
    /// about it, its session closed, and what the plugins keep for it.
    fn forget(&mut self, id: PaneId) {
        self.keep_login(id);
        self.detach_plugins(id);
        if let Some(terminal) = self.terminals.remove(id) {
            if terminal.attention.progress.is_some() {
                self.show_system_progress();
            }
            terminal.close();
        }
        self.renaming = self.renaming.filter(|renamed| *renamed != super::Renaming::Terminal(id));
    }

    /// Apply a Settings change to the window as well as its contents.
    pub(crate) fn apply_terminal_appearance(
        &mut self,
        appearance: TerminalAppearance,
        cx: &mut Context<Self>,
    ) {
        let previous = self.terminal_appearance();
        #[cfg(windows)]
        {
            self.opacity_preview = None;
        }
        crate::pane::apply_window_look(appearance, Some(previous), cx);
        self.set_terminal_appearance(appearance, cx);
    }

    pub(crate) fn terminal_appearance(&self) -> TerminalAppearance {
        #[cfg(windows)]
        if let Some(opacity) = self.opacity_preview {
            return TerminalAppearance { opacity, ..self.appearance };
        }
        self.appearance
    }

    #[cfg(windows)]
    pub(crate) fn preview_terminal_opacity(&mut self, value: Option<u8>, cx: &mut Context<Self>) {
        use cordis_desktop_core::appearance::{Theme, clamp_opacity};

        if value.is_some() && self.appearance.theme != Theme::Frosted {
            return;
        }
        let previous = self.terminal_appearance();
        self.opacity_preview = value.map(|opacity| clamp_opacity(u64::from(opacity)));
        let preview = self.terminal_appearance();
        if preview == previous {
            return;
        }
        crate::pane::apply_window_look(preview, Some(previous), cx);
        let opacity = crate::pane::glass(preview);
        self.apply_glass(opacity, cx);
        // The tint can change often during a drag. Keep the current font,
        // palette and layout, and update just the terminal's transparency.
        for (_, pane) in self.terminals.lives() {
            pane.view.update(cx, |view, cx| {
                let style = cordis_view::TerminalStyle { glass: opacity, ..view.style().clone() };
                view.set_style(style, cx);
            });
        }
        cx.notify();
    }

    pub(crate) fn set_terminal_appearance(
        &mut self,
        appearance: TerminalAppearance,
        cx: &mut Context<Self>,
    ) {
        self.appearance = appearance;
        // The bars go clear over glass, by the decision the terminal makes.
        self.apply_glass(crate::pane::glass(self.terminal_appearance()), cx);
        self.chrome.update(cx, |view, cx| {
            view.workspace.placement = if appearance.vertical_tabs {
                cordis_ui::Placement::Vertical
            } else {
                cordis_ui::Placement::Horizontal
            };
            cx.notify();
        });
        // The terminals take the new look with the chrome's ink (`apply_ink`).
        self.apply_ink(cx);
    }

    fn apply_glass(&self, opacity: Option<f32>, cx: &mut Context<Self>) {
        #[cfg(windows)]
        if let Some((palette, _)) = &self.palette {
            palette.update(cx, |view, cx| view.set_glass(opacity, cx));
        }
        let glass = opacity.is_some();
        let menu_ink = self.chrome.update(cx, |view, cx| {
            view.set_glass(opacity, cx);
            view.chrome_ink()
        });
        self.plugins.panel.update(cx, |view, cx| {
            #[cfg(windows)]
            let ink = menu_ink;
            #[cfg(not(windows))]
            let ink = view.ink;
            if view.glass != glass || view.ink != ink {
                view.glass = glass;
                view.ink = ink;
                cx.notify();
            }
        });
        #[cfg(windows)]
        cordis_ui_gpui::PanelInk::set(menu_ink, cx);
        self.plugins.menu.update(cx, |view, cx| {
            if view.ink != menu_ink {
                view.ink = menu_ink;
                cx.notify();
            }
        });
    }
}
