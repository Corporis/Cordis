//! A tab's state and the accessors every other part reads it through.

use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use cordis_plugin::{Host, Lease, Surface, Tab};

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
    pub(crate) editing: Option<(String, String)>,
    pub(crate) queued_edits: VecDeque<(String, String)>,
    pub(crate) creation: sessions::Creation,
    /// Sessions shown with their windows under them, by id.
    pub(crate) expanded: std::collections::BTreeSet<String>,
    /// The session this terminal showed when its connection went, attached
    /// again by the first list read on the next one.
    pub(crate) resume: Option<Resume>,
    /// The saved target while the reconnect attempt owns it.
    #[cfg(windows)]
    pub(crate) resuming: Option<Resume>,
    /// The lease whose tmux server was last told to pass images through.
    pub(crate) images_passed: Option<u64>,
    pub(crate) shell_checked: Instant,
    pub(crate) lookup: bool,
    pub(crate) scroll: ScrollState,
}

/// A session as a terminal showed it: tmux reuses `$1` after a server
/// restarts, so the name has to match too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Resume {
    pub(crate) id: String,
    pub(crate) name: String,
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
            editing: None,
            queued_edits: VecDeque::new(),
            creation: sessions::Creation::default(),
            expanded: std::collections::BTreeSet::new(),
            resume: None,
            images_passed: None,
            #[cfg(windows)]
            resuming: None,
            shell_checked: earlier(),
            lookup: false,
            scroll: ScrollState::new(),
        }
    }

    pub(crate) fn attached(&self) -> Option<Resume> {
        let id = self.shell_session.clone()?;
        let name = if self.shell_name.is_empty() {
            self.sessions.iter().find(|session| session.id == id)?.name.clone()
        } else {
            self.shell_name.clone()
        };
        Some(Resume { id, name })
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
        let lease = tab.lease.map(|lease| crate::locate::Located::wrap(lease, &shared));
        Self {
            host_id: tab.host_id,
            host_label: tab.host_label,
            surface: tab.surface,
            host: tab.host,
            shared,
            state: Mutex::new(State::new(lease, lease_id)),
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
        if !on {
            state.editing = None;
        }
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

    /// The session this terminal shows, by id and name.
    pub(crate) fn attached(&self) -> Option<Resume> {
        self.lock().attached()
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
        let (pending, edit) = {
            let mut state = self.lock();
            state.busy = false;
            if let Err(error) = result {
                state.error = Some(error);
            }
            (std::mem::take(&mut state.refresh_pending), state.queued_edits.pop_front())
        };
        if let Some((id, value)) = edit {
            self.submit_name(id, value);
        }
        if pending {
            self.refresh();
        }
        // Its controls come back as the work ends.
        self.host.refresh();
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

    /// The host's list, in the one order every tab on it shows, so ⌥N is
    /// the same session wherever it is pressed. This tab's own read stands
    /// in only while the host has none.
    pub(crate) fn listed(&self) -> Vec<Session> {
        let shared = self.shared.remembered(&self.host_id);
        if !shared.is_empty() {
            return shared;
        }
        self.lock().sessions.clone()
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
        let shown = self.listed();
        let merged = {
            let mut state = self.lock();
            let merged = sessions::merge(&shown, listed);
            state.sessions = merged.clone();
            state.loaded = true;
            state.missing = false;
            merged
        };
        self.shared.remember(&self.host_id, merged);
    }

    pub(crate) fn note_shell(&self, tty: Option<String>, session: Option<String>) {
        let changed = {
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
            state.shell_checked = Instant::now();
            changed
        };
        // The list shows it at once, not at the next read of the server:
        // the terminal has switched by the time that answers.
        if changed {
            self.host.refresh();
        }
    }

    pub(crate) fn forget_shell(self: &Arc<Self>) {
        self.hold();
        self.note_shell(None, None);
    }

    pub(crate) fn adopt(&self, session: &Session) {
        let mut sessions = self.listed();
        if let Some(existing) = sessions.iter_mut().find(|item| item.id == session.id) {
            *existing = session.clone();
        } else {
            sessions.push(session.clone());
        }
        {
            let mut state = self.lock();
            if state.shell_session.as_deref() == Some(session.id.as_str()) {
                state.shell_name = session.name.clone();
            }
            state.sessions = sessions.clone();
        }
        self.shared.remember(&self.host_id, sessions);
        self.host.refresh();
    }
}

#[cfg(test)]
mod tests {
    use cordis_plugin::testing::{Blank, FakeHost};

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

    /// Two tabs that read the list in different orders still number it
    /// alike: ⌥2 is one session wherever it is pressed.
    #[test]
    fn every_tab_on_a_host_numbers_the_sessions_alike() {
        let host = Arc::new(FakeHost::default());
        let plugin = Tmux::default();
        let tab = || {
            plugin.open(Tab {
                host_id: "lab".into(),
                host_label: "lab".into(),
                lease: None,
                host: host.clone(),
                surface: Blank::shared(),
                files: None,
            })
        };
        let (first, second) = (tab(), tab());
        first.core.store(vec![info("$1", "dev"), info("$2", "ops")]);
        second.core.store(vec![info("$2", "ops"), info("$1", "dev"), info("$3", "web")]);
        first.core.adopt(&info("$4", "new"));
        assert_eq!(names(&first.core.listed()), ["dev", "ops", "web", "new"]);
        assert_eq!(names(&second.core.listed()), ["dev", "ops", "web", "new"]);
        let offered = |tab: &crate::TmuxTab| {
            cordis_plugin::Attachment::commands(tab)
                .into_iter()
                .map(|offer| (offer.id, offer.title))
                .collect::<Vec<_>>()
        };
        assert_eq!(offered(&first), offered(&second));
    }
}
