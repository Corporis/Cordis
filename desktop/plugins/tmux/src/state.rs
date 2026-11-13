//! A tab's state and the accessors every other part reads it through.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tether_plugin::{Host, Lease, Surface, Tab};

use crate::sessions::{self, Session};
use crate::shared::Shared;
use crate::wheel;

pub(crate) struct Core {
    pub(crate) host_id: String,
    /// The host's name: the shell section's header.
    pub(crate) host_label: String,
    pub(crate) surface: Arc<dyn Surface>,
    pub(crate) host: Arc<dyn Host>,
    pub(crate) shared: Arc<Shared>,
    state: Mutex<State>,
}

pub(crate) struct State {
    pub(crate) closed: bool,
    pub(crate) showing: bool,
    pub(crate) lease: Option<Arc<dyn Lease>>,
    pub(crate) lease_id: Option<u64>,
    pub(crate) sessions: Vec<Session>,
    pub(crate) loaded: bool,
    pub(crate) shell_session: Option<String>,
    pub(crate) shell_name: String,
    pub(crate) shell_tty: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) missing: bool,
    pub(crate) busy: bool,
    pub(crate) refresh_pending: bool,
    pub(crate) epoch: u64,
    pub(crate) follow_after: Instant,
    pub(crate) creation: sessions::Creation,
    pub(crate) opened: Option<String>,
    pub(crate) shell_checked: Instant,
    pub(crate) lookup: bool,
    pub(crate) scroll: ScrollState,
}

/// The wheel's side of a tab: the panes it hit-tests against, the lines
/// still to send, and the panes it put into copy mode.
pub(crate) struct ScrollState {
    pub(crate) panes: Option<Vec<wheel::Pane>>,
    pub(crate) panes_at: Instant,
    pub(crate) pane_generation: u64,
    pub(crate) pane_loading: bool,
    pub(crate) notches: wheel::Notches,
    pub(crate) copied: BTreeSet<String>,
    pub(crate) draining: bool,
    pub(crate) stop_drain: bool,
}

impl ScrollState {
    fn new() -> Self {
        Self {
            panes: None,
            panes_at: earlier(),
            pane_generation: 0,
            pane_loading: false,
            notches: wheel::Notches::default(),
            copied: BTreeSet::new(),
            draining: false,
            stop_drain: false,
        }
    }
}

impl State {
    fn new(lease: Option<Arc<dyn Lease>>, lease_id: Option<u64>) -> Self {
        Self {
            closed: false,
            showing: false,
            lease,
            lease_id,
            sessions: Vec::new(),
            loaded: false,
            shell_session: None,
            shell_name: String::new(),
            shell_tty: None,
            error: None,
            missing: false,
            busy: false,
            refresh_pending: false,
            epoch: 0,
            // Already past, so a list taken as the tab appears is not dropped.
            follow_after: earlier(),
            creation: sessions::Creation::default(),
            opened: None,
            shell_checked: earlier(),
            lookup: false,
            scroll: ScrollState::new(),
        }
    }
}

fn earlier() -> Instant {
    // A clock that started less than a minute ago has no such instant.
    let now = Instant::now();
    now.checked_sub(Duration::from_secs(60)).unwrap_or(now)
}

impl Core {
    pub(crate) fn new(tab: Tab, shared: Arc<Shared>) -> Self {
        let lease_id = tab.lease.as_ref().map(|lease| lease.id());
        Self {
            host_id: tab.host_id,
            host_label: tab.host_label,
            surface: tab.surface,
            host: tab.host,
            shared,
            state: Mutex::new(State::new(tab.lease, lease_id)),
        }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.lock().closed
    }

    pub(crate) fn showing(&self) -> bool {
        self.lock().showing
    }

    pub(crate) fn set_showing(&self, on: bool) -> bool {
        let mut state = self.lock();
        if state.showing == on {
            return false;
        }
        state.showing = on;
        true
    }

    pub(crate) fn has_lease(&self) -> bool {
        self.lock().lease.is_some()
    }

    pub(crate) fn lease(&self) -> Option<Arc<dyn Lease>> {
        self.lock().lease.clone()
    }

    pub(crate) fn busy(&self) -> bool {
        self.lock().busy
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.lock().epoch
    }

    pub(crate) fn shell_session(&self) -> Option<String> {
        self.lock().shell_session.clone()
    }

    pub(crate) fn shell_is(&self, id: &str) -> bool {
        self.lock().shell_session.as_deref() == Some(id)
    }

    pub(crate) fn tty(&self) -> Option<String> {
        self.surface.tty().or_else(|| self.lock().shell_tty.clone())
    }

    pub(crate) fn close(&self) {
        let mut state = self.lock();
        if state.closed {
            return;
        }
        state.closed = true;
        state.scroll.stop_drain = true;
        state.scroll.notches = wheel::Notches::default();
    }

    pub(crate) fn fail(&self, error: &str) {
        self.lock().error = Some(error.to_owned());
    }

    pub(crate) fn begin(&self) -> bool {
        let mut state = self.lock();
        if state.closed || state.busy {
            return false;
        }
        state.busy = true;
        state.error = None;
        true
    }

    pub(crate) fn finish(self: &Arc<Self>, result: Result<(), String>) {
        let pending = {
            let mut state = self.lock();
            state.busy = false;
            if let Err(error) = result {
                state.error = Some(error);
            }
            std::mem::take(&mut state.refresh_pending)
        };
        if pending {
            self.refresh();
        }
    }

    pub(crate) fn hold(&self) {
        let mut state = self.lock();
        state.epoch = state.epoch.wrapping_add(1);
        state.follow_after = Instant::now() + Duration::from_millis(1500);
    }

    pub(crate) fn bump_epoch(&self) -> u64 {
        let mut state = self.lock();
        state.epoch = state.epoch.wrapping_add(1);
        state.epoch
    }

    pub(crate) fn listed(&self) -> Vec<Session> {
        let state = self.lock();
        if state.loaded || !state.sessions.is_empty() {
            return state.sessions.clone();
        }
        drop(state);
        self.shared.remembered(&self.host_id)
    }

    #[cfg(test)]
    pub(crate) fn set_sessions(&self, sessions: Vec<Session>) {
        self.lock().sessions = sessions.clone();
        self.shared.remember(&self.host_id, sessions);
    }

    #[cfg(test)]
    pub(crate) fn set_shell(&self, id: &str) {
        let mut state = self.lock();
        state.shell_session = Some(id.to_owned());
        state.shell_name = id.to_owned();
    }

    pub(crate) fn store(&self, listed: Vec<Session>) {
        let merged = {
            let mut state = self.lock();
            let merged = sessions::merge(&state.sessions, listed);
            state.sessions = merged.clone();
            state.loaded = true;
            state.missing = false;
            merged
        };
        self.shared.remember(&self.host_id, merged);
    }

    pub(crate) fn note_shell(&self, tty: Option<String>, session: Option<String>) {
        {
            let mut state = self.lock();
            let changed = session != state.shell_session;
            if changed {
                state.scroll.copied.clear();
                state.scroll.panes = None;
                state.scroll.pane_generation = state.scroll.pane_generation.wrapping_add(1);
                state.scroll.panes_at = earlier();
            }
            if session.is_none() {
                state.scroll.notches = wheel::Notches::default();
                state.scroll.copied.clear();
                state.shell_name.clear();
            } else if let Some(id) = &session
                && let Some(known) = state.sessions.iter().find(|item| &item.id == id)
            {
                state.shell_name = known.name.clone();
            }
            state.shell_tty = tty;
            state.shell_session = session;
        };
    }

    pub(crate) fn forget_shell(self: &Arc<Self>) {
        self.hold();
        self.note_shell(None, None);
    }

    pub(crate) fn adopt(&self, session: &Session) {
        let sessions = {
            let mut state = self.lock();
            if let Some(existing) = state.sessions.iter_mut().find(|item| item.id == session.id) {
                *existing = session.clone();
            } else {
                state.sessions.push(session.clone());
            }
            if state.shell_session.as_deref() == Some(session.id.as_str()) {
                state.shell_name = session.name.clone();
            }
            state.sessions.clone()
        };
        self.shared.remember(&self.host_id, sessions);
    }
}

#[cfg(test)]
mod tests {
    use tether_plugin::testing::{Blank, FakeHost};

    use super::*;
    use crate::Tmux;
    use crate::fixtures::{info, names};

    #[test]
    fn a_shell_beside_a_client_lists_that_hosts_sessions_before_its_own_read() {
        let host = Arc::new(FakeHost::default());
        let plugin = Tmux::default();
        let client = plugin.open(Tab {
            host_id: "lab".into(),
            host_label: "lab".into(),
            lease: None,
            host: host.clone(),
            surface: Blank::shared(),
            files: None,
        });
        let shell = plugin.open(Tab {
            host_id: "lab".into(),
            host_label: "lab".into(),
            lease: None,
            host: host.clone(),
            surface: Blank::shared(),
            files: None,
        });
        let elsewhere = plugin.open(Tab {
            host_id: "other".into(),
            host_label: "other".into(),
            lease: None,
            host: host.clone(),
            surface: Blank::shared(),
            files: None,
        });
        client.core.set_sessions(vec![info("$1", "dev"), info("$2", "ops")]);
        assert_eq!(names(&shell.core.listed()), ["dev", "ops"]);
        assert!(elsewhere.core.listed().is_empty());
        shell.core.refresh();
        assert_eq!(names(&shell.core.listed()), ["dev", "ops"]);
        assert_eq!(shell.core.lock().error.as_deref(), Some("Not connected."));
        assert!(!shell.core.lock().loaded);
    }
}
