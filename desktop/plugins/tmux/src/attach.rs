//! Reading the list, and attaching this terminal to a session or leaving one.

use std::sync::Arc;
use std::time::Duration;

use tether_plugin::Lease;

use crate::client::client_of;
use crate::sessions::{self, Session};
use crate::state::Core;
use crate::{clients, commands};

/// The clients tmux lists now; none when there is no server or no answer.
async fn client_listing(lease: &dyn Lease) -> String {
    sessions::capture(lease, clients::LIST).await.unwrap_or_default()
}

impl Core {
    pub(crate) fn refresh(self: &Arc<Self>) {
        if self.is_closed() {
            return;
        }
        let remembered = self.shared.remembered(&self.host_id);
        let lease = {
            let mut state = self.lock();
            if !state.loaded && state.sessions.is_empty() && !remembered.is_empty() {
                state.sessions = remembered;
            }
            if state.lease.is_none() {
                state.error = Some("Not connected.".into());
                return;
            }
            if state.busy {
                state.refresh_pending = true;
                return;
            }
            state.busy = true;
            state.error = None;
            state.lease.clone()
        };
        let Some(lease) = lease else { return };
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            let result = core.reload(lease).await;
            core.finish(result);
        }));
    }

    pub(crate) async fn reload(self: &Arc<Self>, lease: Arc<dyn Lease>) -> Result<(), String> {
        match sessions::load(lease.as_ref()).await {
            Ok(listed) => {
                self.store(listed);
                self.note_own_client(lease).await;
                Ok(())
            }
            Err(sessions::LoadFail::Missing(error)) => {
                self.lock().missing = true;
                Err(error)
            }
            Err(sessions::LoadFail::Failed(error)) => Err(error),
        }
    }

    pub(crate) async fn note_own_client(&self, lease: Arc<dyn Lease>) {
        let Some(tty) = self.tty() else {
            if !self.is_closed() && self.lock().shell_tty.is_none() {
                self.note_shell(None, None);
            }
            return;
        };
        let epoch = self.bump_epoch();
        if let Ok(session) = client_of(lease.as_ref(), &tty).await
            && epoch == self.epoch()
            && !self.is_closed()
        {
            self.note_shell(Some(tty), session);
        }
    }

    pub(crate) fn connection_changed(self: &Arc<Self>, lease: Option<Arc<dyn Lease>>) {
        let id = lease.as_ref().map(|lease| lease.id());
        {
            let mut state = self.lock();
            if state.lease_id == id {
                return;
            }
            state.lease = lease.clone();
            state.lease_id = id;
        }
        self.forget_shell();
        self.refresh();
        if lease.is_some() {
            self.shared.ensure_watch(Arc::clone(self));
        }
    }

    pub(crate) fn choose(self: &Arc<Self>, session: Session, window: Option<u32>) {
        if let Some(holder) = self.shared.owner(&self.host_id, &session.id)
            && !Arc::ptr_eq(&holder, self)
        {
            holder.surface.focus();
            if window.is_some() {
                holder.choose(session, window);
            }
            self.surface.dismiss();
            return;
        }
        if self.shell_is(&session.id) && window.is_none() {
            return;
        }
        if !self.has_lease() {
            self.fail("Not connected.");
            return;
        }
        if !self.begin() {
            return;
        }
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            let result = core.open_session(session, window).await;
            core.finish(result);
        }));
    }

    pub(crate) fn claim_terminal(self: &Arc<Self>, terminal: &str) -> bool {
        let target = {
            let book = self.shared.lock();
            let mut matches = book
                .panes
                .get(&self.host_id)
                .into_iter()
                .flatten()
                .filter(|pane| pane.tty == terminal);
            let Some(target) = matches.next() else { return false };
            if matches.any(|other| other != target) {
                return false;
            }
            target.clone()
        };
        let Some(lease) = self.lease() else { return false };
        let showing = self.shell_is(&target.session);
        if !showing
            && (self.shell_session().is_some()
                || self.shared.owner(&self.host_id, &target.session).is_some())
        {
            return false;
        }
        if !self.begin() {
            return false;
        }
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            let result = async {
                if core.is_closed() || core.lease().is_none_or(|current| current.id() != lease.id())
                {
                    return Err("Not connected.".into());
                }
                // The target came from tmux and its pane ID passed is_pane_id.
                sessions::capture(&*lease, &format!("tmux select-pane -t '{}'", target.pane))
                    .await?;
                if showing {
                    sessions::capture(&*lease, &commands::select_window(target.window)).await?;
                } else {
                    let session = match core
                        .listed()
                        .into_iter()
                        .find(|session| session.id == target.session)
                    {
                        Some(session) => session,
                        None => sessions::load(&*lease)
                            .await
                            .ok()
                            .into_iter()
                            .flatten()
                            .find(|session| session.id == target.session)
                            .ok_or("The tmux session closed.")?,
                    };
                    core.open_session(session, Some(target.window)).await?;
                }
                Ok(())
            }
            .await;
            core.finish(result);
        }));
        true
    }

    pub(crate) async fn open_session(
        &self,
        session: Session,
        window: Option<u32>,
    ) -> Result<(), String> {
        if self.is_closed() {
            return Ok(());
        }
        let lease = self.lease().ok_or("Not connected.")?;
        if let Some(tty) = self.tty() {
            return self.open_on(&lease, &tty, &session, window).await;
        }
        // A remote shell never names its tty, so waiting for one only delays
        // the click. A shell this tab does not know as a client is free:
        // attach in it, then learn its tty from the client that appears.
        if self.shell_session().is_none() {
            let before = client_listing(lease.as_ref()).await;
            self.attach_by_typing(&session, window)?;
            self.learn_tty(lease.as_ref(), &before, &session.id).await;
            return Ok(());
        }
        // A client whose tty is not named yet: a local shell still starting.
        if let Some(tty) = self.wait_tty().await {
            return self.open_on(&lease, &tty, &session, window).await;
        }
        Err("This terminal has no name yet.".into())
    }

    /// Polls `list-clients` until the client this terminal just started on
    /// `session` shows, and keeps its tty so the next switch is
    /// `switch-client` rather than a line typed into tmux.
    async fn learn_tty(&self, lease: &dyn Lease, before: &str, session: &str) {
        for _ in 0..15 {
            self.host.sleep(Duration::from_millis(200)).await;
            if self.is_closed() || self.shell_session().is_some() {
                return;
            }
            let after = client_listing(lease).await;
            if let Some(tty) =
                self.surface.tty().or_else(|| clients::newcomer(before, &after, session))
            {
                self.note_shell(Some(tty), Some(session.to_owned()));
                return;
            }
        }
    }

    pub(crate) async fn wait_tty(&self) -> Option<String> {
        if let Some(tty) = self.tty() {
            return Some(tty);
        }
        for _ in 0..15 {
            if self.is_closed() {
                return None;
            }
            self.host.sleep(Duration::from_millis(200)).await;
            if let Some(tty) = self.tty() {
                return Some(tty);
            }
        }
        None
    }

    pub(crate) async fn open_on(
        &self,
        lease: &Arc<dyn Lease>,
        tty: &str,
        chosen: &Session,
        window: Option<u32>,
    ) -> Result<(), String> {
        if self.is_closed() {
            return Ok(());
        }
        let current = client_of(lease.as_ref(), tty).await?;
        if self.is_closed() {
            return Ok(());
        }
        self.note_shell(Some(tty.to_owned()), current.clone());
        if let Some(current) = current {
            if current == chosen.id {
                if let Some(window) = window {
                    sessions::capture(lease.as_ref(), &commands::select_window(window)).await?;
                }
                self.adopt(chosen);
                return Ok(());
            }
            self.hold();
            let command = commands::switch_client(tty, &chosen.id).ok_or(commands::REJECTED)?;
            sessions::capture(lease.as_ref(), &command).await?;
            if self.is_closed() {
                return Ok(());
            }
            self.hold();
            self.note_shell(Some(tty.to_owned()), Some(chosen.id.clone()));
            self.adopt(chosen);
            if let Some(window) = window {
                sessions::capture(lease.as_ref(), &commands::select_window(window)).await?;
            }
            return Ok(());
        }
        self.attach_by_typing(chosen, window)
    }

    pub(crate) fn attach_by_typing(
        &self,
        session: &Session,
        window: Option<u32>,
    ) -> Result<(), String> {
        self.hold();
        let line =
            commands::attach_line(&session.name, &session.id, window).ok_or(commands::REJECTED)?;
        self.surface.run_line(&line);
        self.adopt(session);
        Ok(())
    }

    pub(crate) fn show_shell(self: &Arc<Self>) {
        if self.shell_session().is_none() {
            self.surface.dismiss();
            return;
        }
        if !self.begin() {
            return;
        }
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            let result = core.detach().await;
            if result.is_ok() {
                core.forget_shell();
                core.surface.dismiss();
            }
            core.finish(result);
        }));
    }

    pub(crate) async fn detach(&self) -> Result<(), String> {
        let command = if let Some(tty) = self.tty() {
            commands::detach(&tty)
        } else {
            self.shell_session().as_deref().and_then(commands::detach_session)
        };
        let command = command.ok_or("Not connected.")?;
        let lease = self.lease().ok_or("Not connected.")?;
        sessions::capture(lease.as_ref(), &command).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use tether_plugin::testing::{Blank, FakeHost, FakeLease};
    use tether_plugin::{Attachment, Tab};

    use super::*;
    use crate::Tmux;
    use crate::fixtures::{info, opened};

    #[test]
    fn choosing_a_session_on_another_tab_does_not_take_this_terminal() {
        let host = Arc::new(FakeHost::default());
        let plugin = Tmux::default();
        let first_surface = Blank::shared();
        let first = plugin.open(Tab {
            host_id: "lab".into(),
            host_label: "lab".into(),
            lease: None,
            host: host.clone(),
            surface: first_surface.clone(),
            files: None,
        });
        let second_surface = Blank::shared();
        let second = plugin.open(Tab {
            host_id: "lab".into(),
            host_label: "lab".into(),
            lease: None,
            host: host.clone(),
            surface: second_surface.clone(),
            files: None,
        });
        first.core.set_shell("$1");
        second.core.choose(info("$1", "dev"), None);
        assert!(first_surface.focused.load(Ordering::SeqCst));
        assert!(second_surface.dismissed.load(Ordering::SeqCst));
        assert!(!second_surface.focused.load(Ordering::SeqCst));
        assert_eq!(first.core.shell_session().as_deref(), Some("$1"));
        assert!(second.core.lock().error.is_none());
        assert!(!second.core.busy());
    }

    #[test]
    fn every_server_has_a_dollar_zero_and_another_hosts_is_not_this_one() {
        let host = Arc::new(FakeHost::default());
        let plugin = Tmux::default();
        let local = plugin.open(Tab {
            host_id: "local".into(),
            host_label: "local".into(),
            lease: None,
            host: host.clone(),
            surface: Blank::shared(),
            files: None,
        });
        let remote_surface = Blank::shared();
        let remote = plugin.open(Tab {
            host_id: "remote".into(),
            host_label: "remote".into(),
            lease: None,
            host: host.clone(),
            surface: remote_surface.clone(),
            files: None,
        });
        local.core.set_shell("$0");
        remote.core.choose(info("$0", "main"), None);
        assert!(!remote_surface.focused.load(Ordering::SeqCst));
        assert_eq!(local.core.shell_session().as_deref(), Some("$0"));
        assert_eq!(remote.core.lock().error.as_deref(), Some("Not connected."));
        assert!(remote.core.shell_session().is_none());
    }

    #[test]
    fn an_unnamed_shell_beside_another_client_attaches_at_once() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        lease.respond(clients::LIST, "/dev/pts/2|$2\n");
        let surface = Blank::shared();
        let (_, tab) = opened("lab", &host, Some(lease), surface.clone());
        let result =
            tether_plugin::testing::block_on(tab.core.open_session(info("$1", "dev"), Some(3)));
        assert_eq!(result, Ok(()));
        assert_eq!(
            *surface.lines.lock().unwrap(),
            ["tmux attach-session -t 'dev' \\; select-window -t @3"]
        );
    }

    #[test]
    fn a_pane_target_is_claimed_by_its_own_session_on_its_own_host() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let (plugin, owner) = opened("lab", &host, Some(lease.clone()), Blank::shared());
        owner.core.note_shell(Some("/dev/ttys001".into()), Some("$2".into()));
        let (_, panes) = clients::watch("p|/dev/pts/7|$2|@4|%9\n");
        plugin.shared.lock().panes.insert("lab".into(), panes);
        let shell = plugin.open(Tab {
            host_id: "lab".into(),
            host_label: "lab".into(),
            lease: Some(lease.clone()),
            host: host.clone(),
            surface: Blank::shared(),
            files: None,
        });
        let other = plugin.open(Tab {
            host_id: "elsewhere".into(),
            host_label: "other".into(),
            lease: Some(lease),
            host,
            surface: Blank::shared(),
            files: None,
        });
        assert_eq!(owner.shown_terminals(), ["pts/7"]);
        assert!(!other.claim_terminal("pts/7"));
        assert!(!shell.claim_terminal("pts/7"));
        assert!(owner.claim_terminal("pts/7"));
    }
}
