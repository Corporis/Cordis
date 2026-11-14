//! Hosts in the window, as the Mac `TabSet` keeps them: the strip shows the
//! current host's terminals; choosing a host shows its last terminal, or
//! dials it when it has none; a login's questions go up one at a time; a
//! terminal is connecting, asking, connected, down, or ended.

use std::sync::Arc;

use gpui::{Context, Window};
use tether_desktop::hosts::Host;
use tether_desktop::login;
use tether_desktop::split::PaneId;
use tether_desktop::workspaces::WorkspaceId;
use tether_ffi::{Session, SessionEnding};
use tether_ui::{HostRow, Mark, Presence};
use tokio::sync::mpsc;

use crate::access_sign_in::SignedIn;
use crate::connect::{self, Asker, Question};
use crate::platform::{self, TerminalLayer};
use crate::workspace::Desktop;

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

    fn set_stage(&mut self, pane: Option<PaneId>, stage: Stage, cx: &mut Context<Self>) {
        let Some(pane) = pane else { return };
        // Only a login in progress moves between connecting and asking.
        if matches!(self.stages.get(&pane), Some(Stage::Connecting | Stage::Asking)) {
            self.stages.insert(pane, stage);
            self.sync(cx);
        }
    }

    pub(crate) fn asker(&self, pane: Option<PaneId>) -> Asker {
        Asker { pane, questions: self.questions.clone(), runtime: self.runtime.handle().clone() }
    }

    pub(crate) fn current_host(&self) -> Host {
        self.listed_current().unwrap_or_else(Host::local)
    }

    /// The current host, while the library still lists it.
    pub(crate) fn listed_current(&self) -> Option<Host> {
        self.hosts.iter().find(|host| host.id == self.current).cloned()
    }

    /// After the list changed: a current host that left it — deleted here,
    /// or on another device — gives way to this machine, at the terminal
    /// last shown there.
    pub(crate) fn leave_missing_host(&mut self) {
        let Some(next) = host_after(&self.current, &self.hosts) else { return };
        if let Some(shown) = self.shown() {
            self.last_by_host.insert(self.current.clone(), shown);
        }
        self.current = next;
        let strip = self.strip();
        let last = self.last_by_host.get(&self.current).copied().filter(|id| strip.contains(id));
        if let Some(terminal) = last.or(strip.first().copied()) {
            self.workspaces = self.workspaces.selecting(terminal);
        }
    }

    /// The current host's terminals, in strip order.
    pub(crate) fn strip(&self) -> Vec<PaneId> {
        self.workspaces
            .strip()
            .into_iter()
            .filter(|id| self.host_of.get(id) == Some(&self.current))
            .collect()
    }

    /// The selected terminal, when it is on the current host.
    pub(crate) fn shown(&self) -> Option<PaneId> {
        self.workspaces.selected().filter(|id| self.host_of.get(id) == Some(&self.current))
    }

    pub(crate) fn is_live(&self, id: PaneId) -> bool {
        self.stages.get(&id) == Some(&Stage::Connected)
    }

    fn host_is_live(&self, host: &str) -> bool {
        self.host_of.iter().any(|(id, of)| of == host && self.is_live(*id))
    }

    /// What the host bar shows for the selected terminal (`statusMark`,
    /// `statusColor`).
    pub(crate) fn status(&self) -> (Option<Mark>, Presence) {
        let stage = self.shown().and_then(|id| self.stages.get(&id));
        let mark = match stage {
            Some(Stage::Connecting) => Some(Mark::Connecting),
            Some(Stage::Asking) => Some(Mark::Asking),
            Some(Stage::Down(_)) => Some(Mark::Reconnect),
            Some(Stage::Ended) => Some(Mark::Ended),
            _ => None,
        };
        let presence = match stage {
            Some(Stage::Connected) => Presence::Live,
            Some(Stage::Down(_)) => Presence::Down,
            _ => Presence::Idle,
        };
        (mark, presence)
    }

    /// The route the host bar names for the selected terminal: only while
    /// it is connected, and only when it did not come by the address.
    pub(crate) fn route_shown(&self) -> Option<String> {
        let id = self.shown()?;
        (self.stages.get(&id) == Some(&Stage::Connected)).then(|| self.routes.get(&id).cloned())?
    }

    /// Notes how `id`'s connection came: by `route`, for one it dialled;
    /// the way `lease`'s terminal came, for one on a lease.
    fn note_route(
        &mut self,
        id: PaneId,
        host: &Host,
        route: Option<u32>,
        lease: Option<&Arc<Session>>,
    ) {
        let label = match lease {
            Some(lease) => self
                .panes
                .iter()
                .find(|(_, pane)| Arc::ptr_eq(&pane.session, lease))
                .and_then(|(leader, _)| self.routes.get(leader).cloned()),
            None => connect::route_label(host, &self.hosts, route),
        };
        match label {
            Some(label) => self.routes.insert(id, label),
            None => self.routes.remove(&id),
        };
    }

    /// The picker's rows: the current host, other live hosts, then the idle
    /// ones under a hairline; `⌘1`… by library order.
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
                    shortcut: (*index < 9).then(|| *index as u8 + 1),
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
        if let Some(shown) = self.shown() {
            self.last_by_host.insert(self.current.clone(), shown);
        }
        self.current = host.id.clone();
        let strip = self.strip();
        match self
            .last_by_host
            .get(&host.id)
            .copied()
            .filter(|id| strip.contains(id))
            .or(strip.first().copied())
        {
            Some(terminal) => self.workspaces = self.workspaces.selecting(terminal),
            None => self.open(None, window, cx),
        }
        self.sync(cx);
    }

    /// A terminal on a host away from this machine: another channel on a
    /// live terminal's lease, or a login — asking for a password first only
    /// when nothing else could log in (`passwordSource`).
    pub(crate) fn open_remote(
        &mut self,
        host: Host,
        page: Option<WorkspaceId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(problem) = host.route_problem() {
            self.notice("Could Not Connect", &problem, window);
            return;
        }
        if let Some(lease) = self.lease_for(&host) {
            let id = self.adopt(&host, page);
            self.open_on_lease(id, host, lease, window, cx);
            return;
        }
        let runtime = self.runtime.clone();
        let asker = self.asker(None);
        cx.spawn_in(window, async move |this, cx| {
            let Some(password) = prepare_login(&host, &runtime, &asker).await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.hosts.contains(&host) {
                    return;
                }
                let id = this.adopt(&host, page);
                this.dial(id, host, password, true, window, cx);
            });
        })
        .detach();
    }

    pub(crate) fn lease_for(&self, host: &Host) -> Option<Arc<Session>> {
        if !host.allows_reuse() {
            return None;
        }
        self.host_of
            .iter()
            .filter(|(id, of)| {
                **of == host.id && self.is_live(**id) && self.session_target_matches(**id, host)
            })
            .find_map(|(id, _)| {
                self.panes
                    .get(id)
                    .filter(|pane| pane.session.connection().is_some())
                    .map(|pane| pane.session.clone())
            })
    }

    pub(crate) fn restore_remote(
        &mut self,
        ids: Vec<PaneId>,
        host: Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(lease) = self.lease_for(&host) {
            for id in ids {
                self.open_on_lease(id, host.clone(), lease.clone(), window, cx);
            }
            return;
        }
        let runtime = self.runtime.clone();
        let asker = self.asker(self.workspaces.selected());
        for &id in &ids {
            self.stages.insert(id, Stage::Connecting);
        }
        cx.spawn_in(window, async move |this, cx| {
            let login = prepare_login(&host, &runtime, &asker).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(password) = login {
                    for id in ids {
                        this.dial(id, host.clone(), password.clone(), true, window, cx);
                    }
                } else if let Some(page) =
                    ids.first().and_then(|id| this.workspaces.containing(*id))
                {
                    this.close_page(page.id);
                    this.sync(cx);
                    this.quit_if_emptied(cx);
                }
            });
        })
        .detach();
    }

    /// Another terminal beside `beside` on its lease; a login when it has none.
    pub(crate) fn split_remote(
        &mut self,
        id: PaneId,
        beside: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = self.current_host();
        if let Some(lease) = self.panes.get(&beside).map(|pane| pane.session.clone()).filter(|_| {
            host.allows_reuse()
                && self.is_live(beside)
                && self.session_target_matches(beside, &host)
        }) {
            self.open_on_lease(id, host, lease, window, cx);
        } else {
            self.dial(id, host, None, true, window, cx);
        }
    }

    fn open_on_lease(
        &mut self,
        id: PaneId,
        host: Host,
        lease: Arc<Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.stages.insert(id, Stage::Connecting);
        let history = self.history_launch(id);
        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let leader = lease.clone();
            let session = runtime.spawn(connect::on_lease(lease, history)).await.ok().flatten();
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(session) = session {
                    match TerminalLayer::attach(window) {
                        Ok(layer) => {
                            this.note_route(id, &host, None, Some(&leader));
                            this.attach(id, session, layer, cx);
                        }
                        Err(error) => {
                            session.close();
                            if this.workspaces.containing(id).is_some() {
                                this.stages.insert(id, Stage::Down(error.clone()));
                                this.notice("Could Not Open Terminal", &error, window);
                                this.sync(cx);
                            }
                        }
                    }
                } else {
                    this.dial(id, host, None, true, window, cx);
                }
            });
        })
        .detach();
        self.sync(cx);
    }

    /// A new terminal for `host` in the strip, selected.
    fn adopt(&mut self, host: &Host, page: Option<WorkspaceId>) -> PaneId {
        let id = self.new_terminal_id();
        self.host_of.insert(id, host.id.clone());
        self.current = host.id.clone();
        self.workspaces = self.workspaces.adopting(id, page);
        id
    }

    /// Logs `id` in. A failure asks Close or Retry; a refused login asks
    /// for the password again, and does not offer the saved one. A password
    /// the person typed that worked is offered to be kept.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn dial(
        &mut self,
        id: PaneId,
        host: Host,
        password: Option<String>,
        saved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspaces.containing(id).is_none() {
            return;
        }
        if !self.hosts.contains(&host) {
            self.stages.insert(id, Stage::Down("The host configuration changed.".into()));
            self.sync(cx);
            return;
        }
        let jumps = match host.chain(&self.hosts) {
            Ok(jumps) => jumps,
            Err(problem) => {
                self.stages.insert(id, Stage::Down(problem.clone()));
                self.notice("Could Not Connect", &problem, window);
                self.sync(cx);
                return;
            }
        };
        self.stages.insert(id, Stage::Connecting);
        let history = self.history_launch(id);
        self.sync(cx);
        let layer = TerminalLayer::attach(window);
        let asker = self.asker(Some(id));
        let job = self.runtime.spawn(connect::dial(
            host.clone(),
            jumps,
            password.clone(),
            saved,
            asker.clone(),
            history,
        ));
        cx.spawn_in(window, async move |this, cx| {
            let dialled = match job.await {
                Ok(dialled) => dialled,
                Err(error) => Err(connect::Failure::connection(error.to_string())),
            };
            let failure = match (dialled, layer) {
                (Ok(dialled), Ok(layer)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.note_route(id, &host, dialled.session.route(), None);
                        this.attach(id, dialled.session, layer, cx);
                        if this.panes.contains_key(&id)
                            && let Some(typed) = dialled.typed
                        {
                            this.offer_password(host, typed, cx);
                        }
                    });
                    return;
                }
                (Ok(dialled), Err(error)) => {
                    dialled.session.close();
                    connect::Failure::connection(error)
                }
                (Err(failure), _) => failure,
            };
            if failure.declined {
                let _ = this.update(cx, |this, cx| {
                    this.close_terminal(id);
                    this.sync(cx);
                    this.quit_if_emptied(cx);
                });
                return;
            }
            let screen = this.update(cx, |this, cx| {
                this.workspaces.containing(id)?;
                this.stages.insert(id, Stage::Down(failure.reason.clone()));
                this.sync(cx);
                Some(this.panes.contains_key(&id))
            });
            let Ok(Some(keeps_screen)) = screen else { return };
            // Access wants a sign-in: the browser, then the same login again.
            let mut reason = failure.reason.clone();
            if let Some(hostname) = &failure.sign_in {
                match crate::access_sign_in::sign_in(&asker, &host.display_name(), hostname).await {
                    SignedIn::Kept => {
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.dial(id, host, password, saved, window, cx)
                        });
                        return;
                    }
                    SignedIn::Declined => {
                        if !keeps_screen {
                            let _ = this.update(cx, |this, cx| {
                                this.close_terminal(id);
                                this.sync(cx);
                                this.quit_if_emptied(cx);
                            });
                        }
                        return;
                    }
                    SignedIn::Failed(why) => reason = why,
                }
            }
            let question = login::could_not_connect(&host.display_name(), &reason, keeps_screen);
            let Some(_) = asker.ask(question).await else {
                if !keeps_screen {
                    let _ = this.update(cx, |this, cx| {
                        this.close_terminal(id);
                        this.sync(cx);
                        this.quit_if_emptied(cx);
                    });
                }
                return;
            };
            let refused = failure.refused;
            let password = if refused {
                match asker.ask(login::password(&host.display_name(), &host.address())).await {
                    Some(reply) => reply.values.into_iter().next(),
                    None => {
                        let _ = this.update(cx, |this, cx| {
                            this.close_terminal(id);
                            this.sync(cx);
                            this.quit_if_emptied(cx);
                        });
                        return;
                    }
                }
            } else {
                password
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.dial(id, host, password, !refused, window, cx)
            });
        })
        .detach();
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
        let dialog = tether_desktop::dialog::Dialog::new(
            title,
            None,
            Vec::new(),
            vec![
                tether_desktop::dialog::Action::cancel("Not Now"),
                tether_desktop::dialog::Action::confirm(verb),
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

    /// The status bar's Reconnect ("Restart" here): the same terminal again.
    pub(crate) fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.shown() else { return };
        self.reconnect_pane(id, window, cx);
    }

    pub(crate) fn reconnect_pane(
        &mut self,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(self.stages.get(&id), Some(Stage::Down(_) | Stage::Ended)) {
            return false;
        }
        let Some(host) = self
            .host_of
            .get(&id)
            .and_then(|host_id| self.hosts.iter().find(|host| &host.id == host_id).cloned())
        else {
            return false;
        };
        if !host.is_local() && !self.session_target_matches(id, &host) {
            self.notice(
                "Could Not Reconnect",
                "The host configuration changed. Open a new terminal.",
                window,
            );
            return false;
        }
        if let Some(mut pane) = self.panes.remove(&id) {
            pane.close();
        }
        if host.is_local() {
            self.start_shell(id, window, cx);
        } else {
            self.dial(id, host, None, true, window, cx);
        }
        true
    }

    /// How a session that stopped is shown: a shell that exited ended; a
    /// connection that went away is down, with its reason.
    pub(crate) fn stopped(&mut self, id: PaneId, session: &Arc<Session>, cx: &mut Context<Self>) {
        if !self.panes.get(&id).is_some_and(|pane| Arc::ptr_eq(&pane.session, session)) {
            return;
        }
        let stage = match session.ending() {
            Some(SessionEnding::Lost { cause }) => {
                Stage::Down(format!("The connection was lost. {cause}"))
            }
            _ => Stage::Ended,
        };
        self.stages.insert(id, stage);
        self.disconnect_plugins(id);
        self.sync(cx);
    }

    /// Something that has already happened, and OK (`Dialog.notice`).
    pub(crate) fn notice(&self, title: &str, message: &str, window: &mut Window) {
        let dialog = tether_desktop::dialog::Dialog::notice(title, message);
        // Nothing waits on OK: the sheet stays until it is dismissed.
        drop(platform::ask(window, &dialog));
    }
}

/// Where the window goes when `current` is not among `hosts`: the first
/// listed, which is this machine. `None` while it is still listed.
fn host_after(current: &str, hosts: &[Host]) -> Option<String> {
    if hosts.iter().any(|host| host.id == current) {
        return None;
    }
    hosts.first().map(|host| host.id.clone())
}

/// The password to log in with, asked for only when nothing else can:
/// no live master, no key, no saved password, and no OpenSSH login to ask
/// for itself. `None` when the person
/// declined; `Some(None)` when nothing needs asking.
async fn prepare_login(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
    asker: &Asker,
) -> Option<Option<String>> {
    let probe = host.clone();
    let configured = runtime
        .spawn(async move {
            connect::can_log_in(&probe)
                || connect::openssh::logs_in(&probe)
                || (probe.allows_master() && connect::master_running(&probe).await)
        })
        .await
        .unwrap_or_default();
    let password = if configured {
        None
    } else {
        asker
            .ask(login::password(&host.display_name(), &host.address()))
            .await?
            .values
            .into_iter()
            .next()
    };
    Some(password)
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
}
