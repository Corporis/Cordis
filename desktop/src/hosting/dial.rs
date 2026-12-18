//! Terminals reaching their host: the one way in, for a new tab, a split,
//! a tab restored or handed over, and a reconnect.
//!
//! A shell on this machine starts here. A host already logged in to lends
//! any live terminal's lease. Otherwise one login: a password is asked
//! first only when nothing else could log in, the first terminal dials,
//! and the rest go on its lease once it is up — so a tab of four asks its
//! questions once, not four times at once.

use std::sync::Arc;

use cordis_core::TerminalSession;
use cordis_desktop_core::hosts::Host;
use cordis_desktop_core::login;
use cordis_desktop_core::split::PaneId;
use cordis_view::ChildSurface;
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};

use super::Stage;
use crate::access_sign_in::SignedIn;
use crate::connect::{self, Asker, Dialled, Failure};
use crate::workspace::Desktop;

/// A terminal dialling, and the terminals waiting to go on its lease.
struct Dial {
    id: PaneId,
    host: Host,
    /// A password the person typed for this login.
    password: Option<String>,
    followers: Vec<PaneId>,
}

/// What a failed login comes to.
enum Settle {
    /// Dial again, with this password.
    Retry(Option<String>),
    /// Stop here; the person was told why, or said no themselves.
    Stop,
}

impl Desktop {
    /// The one way `ids`, all on `host`, reach it.
    pub(crate) fn connect_terminals(
        &mut self,
        ids: Vec<PaneId>,
        host: Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if host.is_local() {
            for id in ids {
                self.start_shell(id, window, cx);
            }
            return;
        }
        if let Some((login, route)) = self.login_for(&host) {
            for id in ids {
                self.open_on_lease(id, host.clone(), login.clone(), route.clone(), window, cx);
            }
            return;
        }
        self.log_in(ids, host, window, cx);
    }

    /// One login for `ids`: asking for a password first only when nothing
    /// else could log in (`passwordSource`). A no closes the terminals that
    /// never showed a screen, and leaves the rest as they were.
    fn log_in(
        &mut self,
        ids: Vec<PaneId>,
        host: Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((&first, rest)) = ids.split_first() else { return };
        let followers = rest.to_vec();
        let before: Vec<(PaneId, Option<Stage>)> =
            ids.iter().map(|id| (*id, self.terminals.set_stage(*id, Stage::Connecting))).collect();
        self.sync(cx);
        let (runtime, refused) = (self.runtime.clone(), self.refused.clone());
        let asker = self.asker(Some(first));
        cx.spawn_in(window, async move |this, cx| {
            let password = prepare_login(&host, &runtime, &asker, &refused).await;
            let _ = this.update_in(cx, |this, window, cx| match password {
                Some(password) => {
                    this.dial(Dial { id: first, host, password, followers }, window, cx)
                }
                None => this.declined_login(before, cx),
            });
        })
        .detach();
    }

    fn declined_login(&mut self, before: Vec<(PaneId, Option<Stage>)>, cx: &mut Context<Self>) {
        let ids: Vec<PaneId> = before.iter().map(|(id, _)| *id).collect();
        self.close_unopened(&ids);
        // One closed meanwhile stays closed: `set_stage` brings back nothing.
        for (id, stage) in before {
            if let Some(stage) = stage {
                self.terminals.set_stage(id, stage);
            }
        }
        self.sync(cx);
        self.quit_if_emptied(cx);
    }

    /// Closes those of `ids` that never showed a screen. A tab made only
    /// of them closes as one, so Restore Tab keeps it whole.
    fn close_unopened(&mut self, ids: &[PaneId]) {
        let unopened = |this: &Self, id: &PaneId| {
            this.terminals.live(*id).is_none() && this.workspaces.containing(*id).is_some()
        };
        let pages: Vec<_> = self
            .workspaces
            .pages()
            .iter()
            .filter(|page| page.terminals.iter().all(|id| ids.contains(id) && unopened(self, id)))
            .map(|page| page.id)
            .collect();
        for page in pages {
            self.close_page(page);
        }
        for id in ids {
            if unopened(self, id) {
                self.close_terminal(*id);
            }
        }
    }

    /// Opens `id` on a login already made. One kept after its last
    /// terminal closed may have gone meanwhile: then `id` logs in afresh.
    fn open_on_lease(
        &mut self,
        id: PaneId,
        host: Host,
        login: cordis_core::Connection,
        route: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminals.set_stage(id, Stage::Connecting);
        self.note_dialled(id, &host);
        let history = self.remote_launch(id);
        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let session = runtime
                .spawn(connect::on_lease(login, history))
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update_in(cx, |this, window, cx| match session {
                Ok(session) => this.opened_on_lease(id, route, session, window, cx),
                Err(_) if this.workspaces.containing(id).is_some() => {
                    this.log_in(vec![id], host, window, cx)
                }
                Err(_) => {}
            });
        })
        .detach();
        self.sync(cx);
    }

    fn opened_on_lease(
        &mut self,
        id: PaneId,
        route: Option<String>,
        session: Arc<TerminalSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ChildSurface::attach(window) {
            Ok(surface) => {
                self.note_route(id, route);
                self.attach(id, session, surface, window, cx);
            }
            Err(error) => {
                session.close_in_place();
                if self.workspaces.containing(id).is_some() {
                    self.terminals.set_stage(id, Stage::Down(error.clone()));
                    self.notice("Could Not Open Terminal", &error, window);
                    self.sync(cx);
                }
            }
        }
    }

    /// Logs `dial.id` in. A failure asks Close or Retry; a refused login
    /// asks for the password again, and the saved one is not offered again.
    /// A password the person typed that worked is offered to be kept.
    fn dial(&mut self, dial: Dial, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspaces.containing(dial.id).is_none() {
            // Closed while it waited: the others log in on their own.
            self.connect_terminals(dial.followers, dial.host, window, cx);
            return;
        }
        let jumps = self.reachable(&dial.host).and_then(|()| {
            if dial.host.method == Some(cordis_desktop_core::hosts::ConnectionMethod::JumpHosts) {
                dial.host.chain(&self.hosts)
            } else {
                Ok(Vec::new())
            }
        });
        let jumps = match jumps {
            Ok(jumps) => jumps,
            Err(problem) => return self.unreachable(dial, &problem, window, cx),
        };
        self.terminals.set_stage(dial.id, Stage::Connecting);
        self.note_dialled(dial.id, &dial.host);
        let history = self.remote_launch(dial.id);
        self.sync(cx);
        let surface = ChildSurface::attach(window);
        let asker = self.asker(Some(dial.id));
        let reach = self.terminals.get(dial.id).map(|terminal| &terminal.reach);
        let node = reach.and_then(|reach| reach.node.clone());
        let pin = reach.and_then(|reach| reach.pin.clone());
        let job = self.runtime.spawn(connect::dial(connect::Login {
            host: dial.host.preferring(node.as_deref()),
            jumps,
            typed: dial.password.clone(),
            asker: asker.clone(),
            history,
            refused: self.refused.clone(),
            pin,
        }));
        cx.spawn_in(window, async move |this, cx| {
            let dialled =
                job.await.unwrap_or_else(|error| Err(Failure::connection(error.to_string())));
            match (dialled, surface) {
                (Ok(dialled), Ok(surface)) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.dialled(dial, dialled, surface, window, cx)
                    });
                }
                (Ok(dialled), Err(error)) => {
                    dialled.session.close_in_place();
                    recover(this, dial, Failure::connection(error), asker, cx).await;
                }
                (Err(failure), _) => recover(this, dial, failure, asker, cx).await,
            }
        })
        .detach();
    }

    /// Whether the library still has `host` as it was when the login began.
    fn reachable(&self, host: &Host) -> Result<(), String> {
        if self.hosts.contains(host) {
            Ok(())
        } else {
            Err("The host configuration changed.".into())
        }
    }

    /// A login that cannot start: said, naming the host, and given up.
    fn unreachable(
        &mut self,
        dial: Dial,
        problem: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminals.set_stage(dial.id, Stage::Down(problem.to_owned()));
        let title = format!("Could Not Connect to {}", dial.host.display_name());
        self.notice(&title, problem, window);
        self.give_up(dial, problem, cx);
    }

    fn dialled(
        &mut self,
        dial: Dial,
        dialled: Dialled,
        surface: ChildSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Dial { id, host, followers, .. } = dial;
        if let Some(terminal) = self.terminals.get_mut(id) {
            terminal.reach.node = dialled.node.clone();
            terminal.reach.pin = dialled.pin.clone();
        }
        let route = connect::route_label(&host, &self.hosts);
        let route = match (dialled.node.clone(), route) {
            (Some(node), Some(route)) => Some(format!("{node} · {route}")),
            (node, route) => node.or(route),
        };
        self.note_route(id, route);
        self.attach(id, dialled.session, surface, window, cx);
        if self.terminals.live(id).is_some()
            && let Some(typed) = dialled.typed
        {
            self.refused.accepted(&host, &typed);
            #[cfg(target_os = "macos")]
            if host.is_this_mac() {
                self.offer_this_mac_key(id, cx);
            } else {
                self.offer_password(host.clone(), typed, cx);
            }
            #[cfg(not(target_os = "macos"))]
            self.offer_password(host.clone(), typed, cx);
        }
        self.connect_terminals(followers, host, window, cx);
    }

    /// The login failed: shown as down, and whether it was the saved
    /// password that was refused noted. `None` once the terminal is gone;
    /// otherwise whether it shows a screen.
    fn failed(&mut self, dial: &Dial, failure: &Failure, cx: &mut Context<Self>) -> Option<bool> {
        self.workspaces.containing(dial.id)?;
        if failure.refused && dial.password.is_none() {
            self.refused.refuse(&dial.host);
        }
        self.terminals.set_stage(dial.id, Stage::Down(failure.reason.clone()));
        self.sync(cx);
        Some(self.terminals.live(dial.id).is_some())
    }

    /// The end of a login: the terminal closes if it never showed a screen,
    /// and stays down otherwise; those waiting on it share its fate.
    fn give_up(&mut self, dial: Dial, reason: &str, cx: &mut Context<Self>) {
        let ids: Vec<PaneId> = std::iter::once(dial.id).chain(dial.followers).collect();
        self.close_unopened(&ids);
        for follower in &ids[1..] {
            if self.terminals.live(*follower).is_some() {
                self.terminals.set_stage(*follower, Stage::Down(reason.to_owned()));
            }
        }
        self.sync(cx);
        self.quit_if_emptied(cx);
    }
}

/// After a failed dial: told, then retried or given up as the person chooses.
async fn recover(
    this: WeakEntity<Desktop>,
    dial: Dial,
    failure: Failure,
    asker: Asker,
    cx: &mut AsyncWindowContext,
) {
    let shown = this.update(cx, |this, cx| this.failed(&dial, &failure, cx));
    let Ok(keeps_screen) = shown else { return };
    let Some(keeps_screen) = keeps_screen else {
        let _ = this.update_in(cx, |this, window, cx| this.dial(dial, window, cx));
        return;
    };
    let settle = settle(&failure, &dial, &asker, keeps_screen).await;
    let _ = this.update_in(cx, |this, window, cx| match settle {
        Settle::Retry(password) => this.dial(Dial { password, ..dial }, window, cx),
        Settle::Stop => this.give_up(dial, &failure.reason, cx),
    });
}

/// What the person makes of a failure: a declined question ends quietly;
/// Access may want a sign-in first; otherwise Could Not Connect, and a
/// refused login asks for the password.
async fn settle(failure: &Failure, dial: &Dial, asker: &Asker, keeps_screen: bool) -> Settle {
    if failure.declined {
        return Settle::Stop;
    }
    #[cfg(target_os = "macos")]
    if failure.remote_login {
        return match crate::remote_login::guide(asker).await {
            true => Settle::Retry(dial.password.clone()),
            false => Settle::Stop,
        };
    }
    let name = dial.host.display_name();
    let mut reason = failure.reason.clone();
    if let Some(hostname) = &failure.sign_in {
        match crate::access_sign_in::sign_in(asker, &name, hostname).await {
            SignedIn::Kept => return Settle::Retry(dial.password.clone()),
            SignedIn::Declined => return Settle::Stop,
            SignedIn::Failed(why) => reason = why,
        }
    }
    let mut offers_address = failure.by_source;
    loop {
        let question = login::could_not_connect(&name, &reason, keeps_screen, offers_address);
        let Some(reply) = asker.ask(question).await else { return Settle::Stop };
        if !(offers_address && reply.action == 1) {
            break;
        }
        // Asked for: the address the server saw, then the same question.
        let found = asker.runtime.spawn(cordis_desktop_core::public_address::look_up()).await;
        reason = login::with_address(&reason, found.ok().flatten());
        offers_address = false;
    }
    if !failure.refused {
        return Settle::Retry(dial.password.clone());
    }
    match asker.ask(login::password(&name, &dial.host.address())).await {
        Some(reply) => Settle::Retry(reply.values.into_iter().next()),
        None => Settle::Stop,
    }
}

/// The password to log in with, asked for only when nothing else can:
/// no live master, no key, no saved password, and no OpenSSH login to ask
/// for itself. `None` when the person declined; `Some(None)` when nothing
/// needs asking.
async fn prepare_login(
    host: &Host,
    runtime: &tokio::runtime::Runtime,
    asker: &Asker,
    refused: &connect::Refused,
) -> Option<Option<String>> {
    let (probe, refused) = (host.clone(), refused.clone());
    let configured = runtime
        .spawn(async move {
            connect::can_log_in(&probe, &refused)
                || connect::uses_openssh(&probe)
                || probe.on_tailnet()
        })
        .await
        .unwrap_or_default();
    if configured {
        return Some(None);
    }
    let reply = asker.ask(login::password(&host.display_name(), &host.address())).await?;
    Some(reply.values.into_iter().next())
}
