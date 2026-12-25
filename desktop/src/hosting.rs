//! Hosts in the window, as the Mac `TabSet` keeps them: the strip shows the
//! current host's terminals; choosing a host shows its last terminal, or
//! dials it when it has none; a login's questions go up one at a time; a
//! terminal is connecting, asking, connected, down, or ended.

use std::sync::Arc;

use cordis_core::TerminalSession;
use cordis_desktop_core::hosts::Host;
use cordis_desktop_core::split::PaneId;
use cordis_ui_gpui::{HostRow, Mark, Presence};
use gpui::{Context, Window};
use tokio::sync::mpsc;

use crate::commands::Command;
use crate::connect::{self, Asker, Question};
use crate::platform;
use crate::workspace::{Desktop, Terminals};

mod dial;
pub(crate) mod kept;
mod lost;
#[cfg(target_os = "macos")]
mod this_mac;
mod watch;

/// Where a terminal is in its life (`SessionTab.stage`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    Connecting,
    /// A question of its login is up.
    Asking,
    Connected,
    /// Failed to connect, or lost: the reason, and the way back is Reconnect.
    Down(String),
    Ended,
}

impl Stage {
    /// `stateName`.
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Connecting => "Connecting",
            Self::Asking => "Needs authentication",
            Self::Connected => "Connected",
            Self::Down(_) => "Disconnected",
            Self::Ended => "Ended",
        }
    }
}

impl Desktop {
    /// Puts each login's questions to the window, in the order they come.
    pub(crate) fn listen(
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> mpsc::UnboundedSender<Question> {
        let (sender, mut questions) = mpsc::unbounded_channel::<Question>();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(mut question) = questions.recv().await {
                if question.answer.is_closed() {
                    continue;
                }
                let shown = this.update_in(cx, |this, window, cx| {
                    if question.pane.is_some_and(|id| this.workspaces.containing(id).is_none()) {
                        return None;
                    }
                    this.set_stage(question.pane, Stage::Asking, cx);
                    platform::present_for_question();
                    Some(platform::ask(window, &question.dialog))
                });
                let Ok(reply) = shown else { return };
                let Some(reply) = reply else { continue };
                // Its time to answer starts now that it is up, not while it queued.
                let _ = question.shown.send(());
                // Nobody waiting for the answer: the sheet comes down, so the next can go up.
                let reply = tokio::select! {
                    reply = reply => reply.ok().flatten(),
                    () = question.answer.closed() => {
                        let _ = this.update_in(cx, |_, window, _| platform::dismiss(window));
                        None
                    }
                };
                let _ = this
                    .update(cx, |this, cx| this.set_stage(question.pane, Stage::Connecting, cx));
                let _ = question.answer.send(reply);
            }
        })
        .detach();
        sender
    }

    /// Tells an `ssh` typed in a terminal here which hosts are saved, each
    /// time one asks.
    #[cfg(target_os = "macos")]
    pub(crate) fn follow_typed_ssh(&self, cx: &mut Context<Self>) {
        use crate::connect::terminal_fill::{Known, wanted};
        let mut wanted = wanted();
        cx.spawn(async move |this, cx| {
            while let Some(wants) = wanted.recv().await {
                let known = this.update(cx, |this, _| Known {
                    hosts: this.hosts.clone(),
                    asker: this.asker(None),
                });
                let Ok(known) = known else { return };
                let _ = wants.send(known);
            }
        })
        .detach();
    }

    fn set_stage(&mut self, pane: Option<PaneId>, stage: Stage, cx: &mut Context<Self>) {
        let Some(pane) = pane else { return };
        // Only a login in progress moves between connecting and asking.
        if matches!(self.terminals.stage(pane), Some(Stage::Connecting | Stage::Asking)) {
            self.terminals.set_stage(pane, stage);
            self.sync(cx);
        }
    }

    pub(crate) fn asker(&self, pane: Option<PaneId>) -> Asker {
        Asker { pane, questions: self.questions.clone(), runtime: self.runtime.handle().clone() }
    }

    /// A terminal on this machine, as launch opens one: its own shell, or
    /// in a Mac's sandbox, which has none, This Mac. `false` where there is
    /// neither, an iPhone's.
    pub(crate) fn open_here(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let here = if crate::platform::local_shell() {
            cordis_desktop_core::hosts::LOCAL_ID
        } else if crate::platform::this_mac() {
            cordis_desktop_core::hosts::THIS_MAC_ID
        } else {
            return false;
        };
        if !self.hosts.iter().any(|host| host.id == here) {
            return false;
        }
        self.move_to_host(here.to_owned());
        self.open(None, window, cx);
        true
    }

    /// The current host, while the library still lists it.
    pub(crate) fn listed_current(&self) -> Option<Host> {
        self.hosts.iter().find(|host| host.id == self.current).cloned()
    }

    /// After the list changed: a host that left it — deleted here, or on
    /// another device — takes its terminals with it, their sessions closed;
    /// and when it was the current host, the window gives way to this
    /// machine, at the terminal last shown there.
    pub(crate) fn leave_missing_hosts(&mut self) {
        for id in orphans(&self.terminals, &self.hosts) {
            self.discard_terminal(id);
        }
        self.leave_missing_host();
    }

    fn leave_missing_host(&mut self) {
        let Some(next) = host_after(&self.current, &self.hosts) else { return };
        self.move_to_host(next);
        if let Some(terminal) = self.return_point() {
            self.workspaces = self.workspaces.selecting(terminal);
        }
    }

    /// The window shows `host` now; the terminal it showed is the one to
    /// come back to on the host it leaves.
    pub(crate) fn move_to_host(&mut self, host: String) {
        if let Some(shown) = self.shown() {
            self.terminals.mark_shown(shown);
        }
        self.current = host;
    }

    /// The current host's terminal to show: the last one shown there, or
    /// the first in the strip.
    fn return_point(&self) -> Option<PaneId> {
        let strip = self.strip();
        let last = self.terminals.last_shown_on(&self.current).filter(|id| strip.contains(id));
        last.or(strip.first().copied())
    }

    /// The current host's terminals, in strip order.
    pub(crate) fn strip(&self) -> Vec<PaneId> {
        self.workspaces
            .strip()
            .into_iter()
            .filter(|id| self.terminals.host(*id) == Some(self.current.as_str()))
            .collect()
    }

    /// The selected terminal, when it is on the current host.
    pub(crate) fn shown(&self) -> Option<PaneId> {
        self.workspaces
            .selected()
            .filter(|id| self.terminals.host(*id) == Some(self.current.as_str()))
    }

    pub(crate) fn is_live(&self, id: PaneId) -> bool {
        self.terminals.stage(id) == Some(&Stage::Connected)
    }

    fn host_is_live(&self, host: &str) -> bool {
        self.terminals.on_host(host).any(|id| self.is_live(id))
    }

    /// Whether `id` is one the status bar offers to reconnect: down, or
    /// ended on another machine. A shell here that exited has just ended.
    pub(crate) fn offers_reconnect(&self, id: PaneId) -> bool {
        match self.terminals.stage(id) {
            Some(Stage::Down(_)) => true,
            Some(Stage::Ended) => {
                self.terminals.host(id) != Some(cordis_desktop_core::hosts::LOCAL_ID)
            }
            _ => false,
        }
    }

    /// What the host bar shows for the selected terminal (`statusMark`,
    /// `statusColor`).
    pub(crate) fn status(&self) -> (Option<Mark>, Presence) {
        let stage = self.shown().and_then(|id| self.terminals.stage(id));
        match stage {
            Some(Stage::Connecting) => (Some(Mark::Connecting), Presence::Idle),
            Some(Stage::Asking) => (Some(Mark::Asking), Presence::Idle),
            Some(Stage::Connected) if self.guarding => (Some(Mark::Guarded), Presence::Live),
            Some(Stage::Connected) if self.broadcasts() => {
                (Some(Mark::Broadcasting), Presence::Live)
            }
            Some(Stage::Connected) => (None, Presence::Live),
            Some(Stage::Ended | Stage::Down(_))
                if self.current != cordis_desktop_core::hosts::LOCAL_ID =>
            {
                (Some(Mark::Disconnected), Presence::Down)
            }
            Some(Stage::Down(_)) => (Some(Mark::Reconnect), Presence::Down),
            Some(Stage::Ended) => (Some(Mark::Ended), Presence::Idle),
            None => (None, Presence::Idle),
        }
    }

    /// The route the host bar names for the selected terminal: only while
    /// it is connected, and only when it did not come by the address.
    pub(crate) fn route_shown(&self) -> Option<String> {
        let id = self.shown()?;
        let route = self.terminals.get(id).and_then(|terminal| terminal.reach.route.clone());
        self.is_live(id).then_some(route)?
    }

    /// Records the way `id` came: the route its dial chose, or the one its
    /// lease's login came by.
    pub(crate) fn note_route(&mut self, id: PaneId, route: Option<String>) {
        if let Some(terminal) = self.terminals.get_mut(id) {
            terminal.reach.route = route;
        }
    }

    /// A login `host`'s next terminal may open on, and the way it came: a
    /// live terminal's, or one kept since its last terminal closed.
    pub(crate) fn login_for(
        &mut self,
        host: &Host,
    ) -> Option<(cordis_core::Connection, Option<String>)> {
        let live = self.lease_for(host).and_then(|lease| {
            let route = self
                .terminals
                .lives()
                .find(|(_, pane)| Arc::ptr_eq(&pane.session, &lease))
                .and_then(|(leader, _)| self.terminals.get(leader)?.reach.route.clone());
            Some((lease.connection()?, route))
        });
        live.or_else(|| self.take_kept(host))
    }

    /// The host `id` is dialled as: what its lease is lent against, and
    /// what a Reconnect checks the library's version against.
    pub(crate) fn note_dialled(&mut self, id: PaneId, host: &Host) {
        if let Some(terminal) = self.terminals.get_mut(id) {
            terminal.reach.dialled = Some(host.clone());
        }
    }

    /// A live terminal's session on `host`, dialled as the library has it
    /// now, whose lease another terminal can share.
    pub(crate) fn lease_for(&self, host: &Host) -> Option<Arc<TerminalSession>> {
        if !host.allows_reuse() {
            return None;
        }
        self.terminals
            .on_host(&host.id)
            .filter(|id| self.is_live(*id) && self.terminals.dialled_as(*id, host))
            .find_map(|id| {
                self.terminals
                    .live(id)
                    .filter(|pane| pane.session.connection().is_some())
                    .map(|pane| pane.session.clone())
            })
    }

    /// The picker's rows: the current host, other live hosts, then the idle
    /// ones under a hairline; each with the chord that switches to it, by
    /// library order.
    pub(crate) fn host_rows(&self) -> (Vec<HostRow>, Vec<String>) {
        let order: Vec<(usize, &Host)> = self.hosts.iter().enumerate().collect();
        let current = order.iter().filter(|(_, host)| host.id == self.current);
        let live =
            order.iter().filter(|(_, host)| host.id != self.current && self.host_is_live(&host.id));
        let idle = order
            .iter()
            .filter(|(_, host)| host.id != self.current && !self.host_is_live(&host.id));
        let mut rows = Vec::new();
        let mut ids = Vec::new();
        let mut seen_live = false;
        let shown = self.shown();
        for (group, members) in
            [(0, current.collect::<Vec<_>>()), (1, live.collect()), (2, idle.collect())]
        {
            for (position, (index, host)) in members.into_iter().enumerate() {
                let divider = group == 2 && position == 0 && seen_live;
                seen_live = true;
                rows.push(HostRow {
                    name: host.display_name(),
                    caption: if host.is_local() { "Local machine".into() } else { host.address() },
                    live: self.host_is_live(&host.id),
                    current: host.id == self.current,
                    shortcut: self
                        .bindings
                        .available_chord(Command::Host(*index), |chord| {
                            self.plugin_chord(shown, chord).is_none()
                        })
                        .map(|chord| chord.symbols()),
                    divider_above: divider,
                });
                ids.push(host.id.clone());
            }
        }
        (rows, ids)
    }

    /// Choosing a host (`HostPicker.choose`, ⌘1…): back to its last terminal,
    /// or a new one when it has none.
    pub(crate) fn choose_host(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.hosts.iter().find(|host| host.id == id).cloned() else { return };
        self.move_to_host(host.id);
        match self.return_point() {
            Some(terminal) => self.workspaces = self.workspaces.selecting(terminal),
            None => self.open(None, window, cx),
        }
        self.sync(cx);
    }

    /// `ConnectionDialog.keep`: a password that worked, offered to the
    /// keychain — "Update" when one is saved. Not Now holds for the run.
    fn offer_password(&mut self, host: Host, typed: String, cx: &mut Context<Self>) {
        if self.kept_declined.contains(&host.id) {
            return;
        }
        let replacing = connect::saved_password(&host).is_some_and(|saved| saved != typed);
        if connect::saved_password(&host).as_deref() == Some(typed.as_str()) {
            return;
        }
        let name = host.display_name();
        let (title, verb) = if replacing {
            (format!("Update the saved password for {name}?"), "Update")
        } else {
            (format!("Save the password for {name}?"), "Save")
        };
        let dialog = cordis_desktop_core::dialog::Dialog::new(
            title,
            None,
            Vec::new(),
            vec![
                cordis_desktop_core::dialog::Action::cancel("Not Now"),
                cordis_desktop_core::dialog::Action::confirm(verb),
            ],
        );
        let asker = self.asker(None);
        cx.spawn(async move |this, cx| {
            let keep = asker.ask(dialog).await.is_some();
            let _ = this.update(cx, |this, cx| {
                if !keep {
                    this.kept_declined.insert(host.id.clone());
                    return;
                }
                this.keep_password(&host, typed, cx);
            });
        })
        .detach();
    }

    /// Something that has already happened, and OK (`Dialog.notice`).
    pub(crate) fn notice(&self, title: &str, message: &str, window: &mut Window) {
        let dialog = cordis_desktop_core::dialog::Dialog::notice(title, message);
        // Nothing waits on OK: the sheet stays until it is dismissed.
        drop(platform::ask(window, &dialog));
    }
}

/// The terminals whose host is no longer among `hosts`.
fn orphans(terminals: &Terminals, hosts: &[Host]) -> Vec<PaneId> {
    let mut gone: Vec<PaneId> = terminals
        .ids()
        .filter(|id| terminals.host(*id).is_some_and(|of| !hosts.iter().any(|host| host.id == of)))
        .collect();
    gone.sort_by_key(|id| id.0);
    gone
}

/// Where the window goes when `current` is not among `hosts`: the first
/// listed, which is this machine. `None` while it is still listed.
fn host_after(current: &str, hosts: &[Host]) -> Option<String> {
    if hosts.iter().any(|host| host.id == current) {
        return None;
    }
    hosts.first().map(|host| host.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_current_host_that_left_the_list_gives_way_to_this_machine() {
        let remote = Host { id: "B".into(), ..Host::local() };
        let listed = [Host::local(), remote];
        assert_eq!(host_after("B", &listed), None);
        assert_eq!(host_after("B", &listed[..1]), Some(Host::local().id));
        assert_eq!(host_after("B", &[]), None);
    }

    /// A host deleted from the library leaves no terminal running behind it.
    #[test]
    fn a_host_that_left_the_list_takes_its_terminals() {
        let remote = Host { id: "B".into(), ..Host::local() };
        let mut terminals = Terminals::default();
        for host in [Host::local().id, "B".to_owned(), "B".to_owned()] {
            terminals.create(&host);
        }
        assert!(orphans(&terminals, &[Host::local(), remote]).is_empty());
        assert_eq!(orphans(&terminals, &[Host::local()]), [PaneId(2), PaneId(3)]);
    }
}
