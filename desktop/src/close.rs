//! Closing what may still be working: the Mac `requestClose` and
//! `requestCloseWorkspace`.
//!
//! An ended shell closes at once. A live one is listed first (two seconds
//! at most); idle, it closes; otherwise the question names it, says what
//! may stop, and the verb is the close itself — destructive, no Return, the
//! same chord again confirms. One close is asked at a time.

use std::sync::Arc;
use std::time::Duration;

use cordis_core::TerminalSession;
use cordis_desktop_core::activity::{self, Activity};
use cordis_desktop_core::dialog::{Dialog, Role, Shortcut};
use cordis_desktop_core::split::PaneId;
use cordis_desktop_core::workspaces::WorkspaceId;
use gpui::{Context, Window};

use crate::commands::Command;
use crate::platform;
use crate::workspace::Desktop;

/// How long a listing may take before nothing is claimed about the shell.
const CHECK: Duration = Duration::from_secs(2);

impl Desktop {
    /// ⌘W, a chip's close box.
    pub(crate) fn request_close(
        &mut self,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing {
            return;
        }
        let Some(session) = self.live(id) else {
            self.close_terminal(id);
            self.sync(cx);
            self.quit_if_emptied(cx);
            return;
        };
        self.closing = true;
        let listing = self.runtime.spawn(check(session));
        cx.spawn_in(window, async move |this, cx| {
            let activity = listing.await.unwrap_or(Activity::Unknown);
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(message) = activity.close_message() else {
                    this.closing = false;
                    this.close_terminal(id);
                    this.sync(cx);
                    this.quit_if_emptied(cx);
                    return;
                };
                let name = this.title_of(id).unwrap_or_default();
                let title =
                    if name.is_empty() { "Close?".to_owned() } else { format!("Close {name}?") };
                let dialog = Dialog::confirm(
                    title,
                    Some(message),
                    "Close Terminal",
                    Role::Destructive,
                    vec![Shortcut::Command('w')],
                );
                this.confirm(Command::CloseTerminal, dialog, window, cx, move |this, cx| {
                    this.close_terminal(id);
                    this.sync(cx);
                    this.quit_if_emptied(cx);
                });
            });
        })
        .detach();
    }

    /// ⌥⌘W: every terminal on the page, each listed; one question for all.
    pub(crate) fn request_close_tab(
        &mut self,
        page: WorkspaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.workspaces.pages().iter().find(|p| p.id == page).cloned() else {
            return;
        };
        if self.closing {
            return;
        }
        self.closing = true;
        let listings: Vec<_> = workspace
            .terminals
            .iter()
            .filter_map(|id| {
                self.live(*id).map(|session| (*id, self.runtime.spawn(check(session))))
            })
            .collect();
        cx.spawn_in(window, async move |this, cx| {
            let mut found = Vec::new();
            for (id, listing) in listings {
                found.push((id, listing.await.unwrap_or(Activity::Unknown)));
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.close_tab_listed(page, &workspace.name, &found, window, cx)
            });
        })
        .detach();
    }

    /// The tab closes at once when nothing in it is working; otherwise the
    /// question names what may stop.
    fn close_tab_listed(
        &mut self,
        page: WorkspaceId,
        name: &str,
        found: &[(PaneId, Activity)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let notes: Vec<String> = found
            .iter()
            .filter_map(|(id, activity)| {
                let name = self.title_of(*id).unwrap_or_default();
                activity.close_message().map(|message| format!("{name}: {message}"))
            })
            .collect();
        let close = move |this: &mut Self, cx: &mut Context<Self>| {
            this.close_page(page);
            this.sync(cx);
            this.quit_if_emptied(cx);
        };
        if notes.is_empty() {
            self.closing = false;
            close(self, cx);
            return;
        }
        let dialog = Dialog::confirm(
            format!("Close {name}?"),
            Some(notes.join("\n\n")),
            "Close Tab",
            Role::Destructive,
            vec![Shortcut::CommandOption('w')],
        );
        self.confirm(Command::CloseTab, dialog, window, cx, close);
    }

    /// Asks, and runs `close` only on the destructive verb.
    fn confirm(
        &mut self,
        command: Command,
        dialog: Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
        close: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let verb = dialog.actions.iter().position(|action| action.role == Role::Destructive);
        let answer = self.ask_close(command, window, &dialog);
        cx.spawn(async move |this, cx| {
            let chosen = answer.await.ok().flatten().map(|reply| reply.action);
            let _ = this.update(cx, |this, cx| {
                this.closing = false;
                if chosen.is_some() && chosen == verb {
                    close(this, cx);
                }
            });
        })
        .detach();
    }

    /// ⌘Q, and Quit from When the Window Closes. Nothing live quits at once.
    ///
    /// A Dock Quit, a logout or a restart is held by AppKit until it hears
    /// yes or no, so every way out of here answers it (`answer_terminate`).
    pub(crate) fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            // Another question is up. It is not this one's to answer: no.
            platform::answer_terminate(false);
            return;
        }
        let live = self.terminals.lives().filter(|(id, _)| self.is_live(*id)).count();
        let Some(message) = cordis_desktop_core::quick::quit_message(live) else {
            self.quit_now(cx);
            return;
        };
        self.closing = true;
        platform::present_for_question();
        let dialog = Dialog::confirm(
            "Quit Cordis?",
            Some(message),
            "Quit",
            Role::Destructive,
            vec![Shortcut::Command('q')],
        );
        let answer = self.ask_close(Command::Quit, window, &dialog);
        cx.spawn(async move |this, cx| {
            let reply = answer.await.ok().flatten();
            let asked = this.update(cx, |this, cx| {
                this.closing = false;
                if reply.as_ref().is_some_and(|reply| dialog.affirms(reply)) {
                    this.quit_now(cx);
                } else {
                    platform::answer_terminate(false);
                }
            });
            if asked.is_err() {
                platform::answer_terminate(false);
            }
        })
        .detach();
    }

    fn ask_close(
        &self,
        command: Command,
        window: &Window,
        dialog: &Dialog,
    ) -> tokio::sync::oneshot::Receiver<Option<cordis_desktop_core::dialog::Reply>> {
        #[cfg(windows)]
        {
            platform::ask_with_confirmation(window, dialog, self.bindings.active_slots(command))
        }
        #[cfg(not(windows))]
        {
            let _ = command;
            platform::ask(window, dialog)
        }
    }

    /// When the Last Tab Closes ▸ Quit, once nothing is open on any host.
    /// Nothing live is left to ask about.
    pub(crate) fn quit_if_emptied(&mut self, cx: &mut Context<Self>) {
        if self.workspaces.pages().is_empty()
            && cordis_desktop_core::quick::Preferences::load().quit_after_last_tab
        {
            self.quit_now(cx);
        }
    }

    /// Yes to the quit AppKit holds, or a quit of our own when it holds none.
    fn quit_now(&mut self, cx: &mut Context<Self>) {
        self.checkpoint_for_quit();
        platform::allow_close();
        if !platform::answer_terminate(true) {
            cx.quit();
        }
    }

    /// The session of a terminal whose shell is still running.
    fn live(&self, id: PaneId) -> Option<Arc<TerminalSession>> {
        if !self.is_live(id) {
            return None;
        }
        self.terminals.live(id).map(|pane| pane.session.clone())
    }
}

/// `ShellActivity.check`: the process table, read over the terminal's own
/// lease, for the terminal's tty.
async fn check(session: Arc<TerminalSession>) -> Activity {
    let (Some(connection), Some(tty)) = (session.connection(), session.terminal_name()) else {
        return Activity::Unknown;
    };
    let terminal = activity::device(tty).unwrap_or_else(|| tty.to_owned());
    let listing = connection.execute(activity::LIST_COMMAND);
    match tokio::time::timeout(CHECK, listing).await {
        Ok(Ok(output)) if output.status == Some(0) => {
            activity::parse(&String::from_utf8_lossy(&output.stdout), &terminal)
        }
        _ => Activity::Unknown,
    }
}
