//! Sessions that stop, and the way back: Reconnect.
//!
//! A shell that exited has ended, and nothing is asked. A connection that
//! went away is down: its host's lost-connection question goes up — one
//! per host at a time, so a sleep that drops ten tabs asks once — and its
//! Reconnect brings back every terminal of that host that is down. One that
//! went while the app was away — a phone in a pocket — is not asked about:
//! its host's terminals reconnect when the app is back in front. A phone
//! suspends the app while it is away, so a connection the time away took
//! is often only found gone once the app is back: one lost just after the
//! return reconnects the same way (`background::Away`), as does one whose
//! link was found dead after a sleep or a network change (`watch`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use cordis_core::{Ending, TerminalSession};
use cordis_desktop_core::hosts::Host;
use cordis_desktop_core::login;
use cordis_desktop_core::split::PaneId;
use gpui::{Context, Window};

use super::Stage;
use crate::workspace::{Desktop, Terminals};

/// How long the terminals found gone just after a return are gathered, so
/// a host's are reconnected on one login.
const GATHER: Duration = Duration::from_millis(500);

impl Desktop {
    /// The status bar's Reconnect ("Restart" here): the same terminal again.
    pub(crate) fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.shown() else { return };
        self.reconnect_pane(id, window, cx);
    }

    /// `id` again, when it is down or ended: `false` when it is not, or
    /// cannot be (its host left, or changed, which is said).
    pub(crate) fn reconnect_pane(
        &mut self,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(host) = self.reconnectable(id, window) else { return false };
        self.reconnect_terminals(vec![id], host, window, cx);
        true
    }

    fn reconnectable(&self, id: PaneId, window: &mut Window) -> Option<Host> {
        if !matches!(self.terminals.stage(id), Some(Stage::Down(_) | Stage::Ended)) {
            return None;
        }
        let host_id = self.terminals.host(id)?;
        let host = self.hosts.iter().find(|host| host.id == host_id)?.clone();
        if !self.terminals.dialled_as(id, &host) {
            let title = format!("Could Not Reconnect to {}", host.display_name());
            self.notice(&title, "The host configuration changed. Open a new terminal.", window);
            return None;
        }
        Some(host)
    }

    fn reconnect_terminals(
        &mut self,
        ids: Vec<PaneId>,
        host: Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A Mac a notice led to lets in only the key of its present run.
        #[cfg(target_os = "ios")]
        if let Some((mac, target)) = self.noticed_from(&host.id) {
            return self.renew_noticed(ids, host, mac, target, window, cx);
        }
        self.redial(ids, host, window, cx);
    }

    /// The old sessions' history is written out now; each last screen
    /// stays until its new session takes its place (`attach`), so a
    /// reconnect that fails sets the terminal aside rather than closing it.
    pub(crate) fn redial(
        &mut self,
        ids: Vec<PaneId>,
        host: Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for id in &ids {
            if let Some(pane) = self.terminals.live(*id) {
                pane.session.close_in_place();
            }
        }
        self.connect_terminals(ids, host, window, cx);
    }

    /// How a session that stopped is shown: a shell that exited ended; a
    /// connection that went away is down, and its host's question asked.
    pub(crate) fn stopped(
        &mut self,
        id: PaneId,
        session: &Arc<TerminalSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.terminals.live(id).is_some_and(|pane| Arc::ptr_eq(&pane.session, session)) {
            return;
        }
        // Only a live session stops: one closed for a reconnect already
        // gave way to the login under way.
        if !self.is_live(id) {
            return;
        }
        #[cfg(target_os = "ios")]
        if self.not_on_the_mac(id, session.ending().as_ref(), window, cx) {
            return;
        }
        let stage = stage_after(session.ending());
        self.terminals.set_stage(id, stage.clone());
        self.disconnect_plugins(id);
        self.check_history(id, cx);
        if let Stage::Down(reason) = stage {
            match self.terminals.host(id).map(str::to_owned) {
                // Nobody to ask: the app is away. It reconnects on its return.
                Some(host) if !self.foreground => {
                    self.lost_away.insert(host);
                }
                // Lost to the time away, found just after the return; or
                // ended here because its link stopped answering (`watch`).
                Some(host) if self.lost_to_suspension() || self.lost_away.contains(&host) => {
                    self.lost_away.insert(host);
                    self.reconnect_lost_away_soon(window, cx);
                }
                _ => self.ask_lost(id, reason, window, cx),
            }
        }
        self.sync(cx);
    }

    /// Connection Lost, for `id`'s host, unless that host's is already up.
    /// Reconnect brings back every terminal of the host that is down; Not
    /// Now leaves them as they are.
    fn ask_lost(
        &mut self,
        id: PaneId,
        reason: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host_id = self.terminals.host(id);
        let Some(host) = self.hosts.iter().find(|host| Some(host.id.as_str()) == host_id) else {
            return;
        };
        let host = host.clone();
        if !self.lost_asking.insert(host.id.clone()) {
            return;
        }
        let dialog = login::lost(&host.display_name(), &reason, host.is_local());
        let asker = self.asker(None);
        cx.spawn_in(window, async move |this, cx| {
            let again = asker.ask(dialog).await.is_some();
            let _ = this.update_in(cx, |this, window, cx| {
                this.lost_asking.remove(&host.id);
                if again {
                    this.reconnect_host(&host.id, window, cx);
                }
            });
        })
        .detach();
    }

    /// Back in front: what went down while away reconnects, as Reconnect
    /// would — a host that needs a password or a code asks now, with the
    /// person here — and a terminal that showed tmux attaches again.
    pub(crate) fn reconnect_lost_away(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.foreground || self.lost_away.is_empty() {
            return;
        }
        let mut hosts: Vec<String> = self.lost_away.drain().collect();
        hosts.sort();
        for host in hosts {
            self.reconnect_host(&host, window, cx);
        }
    }

    /// Whether a connection lost now was taken by the app's suspension.
    fn lost_to_suspension(&self) -> bool {
        crate::platform::KEEPS_IN_BACKGROUND && self.background.away.took(Instant::now())
    }

    fn reconnect_lost_away_soon(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(GATHER).await;
            let _ = this.update_in(cx, |this, window, cx| this.reconnect_lost_away(window, cx));
        })
        .detach();
    }

    /// Every terminal of `host` that is down, on one login.
    fn reconnect_host(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        let down = down_on(host, &self.terminals);
        let Some(&first) = down.first() else { return };
        let Some(host) = self.reconnectable(first, window) else { return };
        let ids: Vec<PaneId> =
            down.into_iter().filter(|id| self.terminals.dialled_as(*id, &host)).collect();
        self.reconnect_terminals(ids, host, window, cx);
        self.sync(cx);
    }
}

/// A shell that exited, or was closed, ended; a connection lost is down,
/// with why.
fn stage_after(ending: Option<Ending>) -> Stage {
    match ending {
        Some(Ending::Lost(cause)) => Stage::Down(login::lost_because(&cause)),
        _ => Stage::Ended,
    }
}

/// `host`'s terminals that are down, oldest first.
fn down_on(host: &str, terminals: &Terminals) -> Vec<PaneId> {
    let mut down: Vec<PaneId> = terminals
        .on_host(host)
        .filter(|id| matches!(terminals.stage(*id), Some(Stage::Down(_))))
        .collect();
    down.sort_by_key(|id| id.0);
    down
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_connection_is_down_with_why_and_an_exit_is_the_end() {
        let lost = stage_after(Some(Ending::Lost("Broken pipe.".into())));
        assert_eq!(lost, Stage::Down("The connection was lost. Broken pipe.".into()));
        assert_eq!(stage_after(Some(Ending::Exited(0))), Stage::Ended);
        assert_eq!(stage_after(Some(Ending::Closed)), Stage::Ended);
        assert_eq!(stage_after(None), Stage::Ended);
    }

    /// Reconnect from a lost host's question brings back what is down
    /// there, and leaves what ended, and other hosts, alone.
    #[test]
    fn reconnect_takes_every_terminal_of_the_host_that_is_down() {
        let mut terminals = Terminals::default();
        let stages = [
            ("A", Stage::Down("lost".into())),
            ("A", Stage::Ended),
            ("A", Stage::Down("lost".into())),
            ("B", Stage::Down("lost".into())),
        ];
        for (host, stage) in stages {
            let id = terminals.create(host);
            terminals.set_stage(id, stage);
        }
        terminals.create("A");
        assert_eq!(down_on("A", &terminals), [PaneId(1), PaneId(3)]);
    }
}
