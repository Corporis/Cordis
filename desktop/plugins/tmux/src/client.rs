//! Which session this terminal's tmux client shows.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tether_plugin::Lease;

use crate::state::Core;
use crate::{clients, sessions, wheel};

impl Core {
    pub(crate) fn note_clients(self: &Arc<Self>, text: &str, epoch: u64, now: Instant) {
        let refresh = {
            let state = self.lock();
            if epoch != state.epoch || state.busy || state.closed || now < state.follow_after {
                return;
            }
            let tty = self.surface.tty().or_else(|| state.shell_tty.clone());
            let Some(tty) = tty else { return };
            let session = clients::session_for(&tty, text);
            let changed = session != state.shell_session;
            drop(state);
            self.note_shell(Some(tty), session);
            changed && self.has_lease()
        };
        if refresh {
            self.refresh();
        }
    }

    pub(crate) fn lookup_client(self: &Arc<Self>) {
        let lease = {
            let mut state = self.lock();
            if state.lookup || state.closed {
                return;
            }
            let Some(lease) = state.lease.clone() else { return };
            let tty = self.surface.tty();
            let recent = state.shell_checked.elapsed() < Duration::from_secs(1);
            if recent && (tty.is_none() || tty.as_deref() == state.shell_tty.as_deref()) {
                return;
            }
            state.shell_checked = Instant::now();
            state.lookup = true;
            lease
        };
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            core.find_client(lease).await;
            let pending = core.shell_session().is_some() && core.lock().scroll.notches.lines() != 0;
            core.lock().lookup = false;
            // Lines held while the tty was unnamed scroll once it is a client.
            if pending {
                core.start_drain();
            }
        }));
    }

    pub(crate) async fn find_client(&self, lease: Arc<dyn Lease>) {
        for attempt in 0..15 {
            if self.is_closed() {
                return;
            }
            let Some(tty) = self.surface.tty() else {
                if attempt == 14 {
                    return;
                }
                self.host.sleep(Duration::from_millis(200)).await;
                continue;
            };
            match client_of(lease.as_ref(), &tty).await {
                Ok(session) => {
                    if self.is_closed() {
                        return;
                    }
                    if self.surface.tty().as_deref() != Some(tty.as_str()) {
                        continue;
                    }
                    self.deliver(&tty, session);
                    return;
                }
                Err(_) => {
                    if !self.is_closed() && self.shell_session().is_none() {
                        self.deliver(&tty, None);
                    }
                    return;
                }
            }
        }
    }

    pub(crate) fn deliver(&self, tty: &str, session: Option<String>) {
        self.note_shell(Some(tty.to_owned()), session.clone());
        if self.is_closed() {
            self.lock().scroll.notches = wheel::Notches::default();
            return;
        }
        if session.is_none() {
            let pending = self.lock().scroll.notches.take();
            if pending.lines == 0 {
                return;
            }
            if self.surface.mouse() {
                self.surface.report_wheel(pending.lines, pending.column, pending.row);
            } else {
                self.surface.scroll_history(pending.lines);
            }
        }
    }
}

pub(crate) async fn client_of(lease: &dyn Lease, tty: &str) -> Result<Option<String>, String> {
    match sessions::capture(lease, clients::LIST).await {
        Ok(text) => Ok(clients::session_for(tty, &text)),
        Err(error) => {
            let lower = error.to_ascii_lowercase();
            if lower.contains("no server running")
                || lower.contains("no clients")
                || lower.contains("no such file")
            {
                Ok(None)
            } else {
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tether_plugin::testing::{Blank, FakeHost};

    use super::*;
    use crate::SYMBOL;
    use crate::fixtures::opened;

    #[test]
    fn the_client_list_follows_a_session_chosen_in_the_terminal() {
        let host = Arc::new(FakeHost::default());
        let surface = Blank::shared();
        *surface.tty.lock().unwrap() = Some("/dev/ttys001".into());
        let (_, tab) = opened("lab", &host, None, surface);
        let now = Instant::now();
        tab.core.note_clients("/dev/ttys001|$2\n/dev/ttys002|$3\n", tab.core.epoch(), now);
        assert_eq!(tab.core.shell_session().as_deref(), Some("$2"));
        assert_eq!(tab.core.mark().unwrap().symbol, SYMBOL);
        tab.core.note_clients("ttys001|$9\n", tab.core.epoch(), now);
        assert_eq!(tab.core.shell_session().as_deref(), Some("$9"));
        let seen = tab.core.epoch();
        tab.core.hold();
        tab.core.note_clients("ttys001|$1\n", seen, now + Duration::from_secs(10));
        assert_eq!(tab.core.shell_session().as_deref(), Some("$9"));
        tab.core.note_clients("ttys001|$1\n", tab.core.epoch(), now);
        assert_eq!(tab.core.shell_session().as_deref(), Some("$9"));
        tab.core.note_clients("ttys001|$1\n", tab.core.epoch(), now + Duration::from_secs(10));
        assert_eq!(tab.core.shell_session().as_deref(), Some("$1"));
        tab.core.note_clients("/dev/ttys002|$3\n", tab.core.epoch(), now + Duration::from_secs(10));
        assert!(tab.core.shell_session().is_none());
        tab.core.note_clients("ttys001|$4\n", tab.core.epoch(), now + Duration::from_secs(10));
        assert_eq!(tab.core.shell_session().as_deref(), Some("$4"));
        tab.core.lock().busy = true;
        tab.core.note_clients("ttys001|$5\n", tab.core.epoch(), now + Duration::from_secs(10));
        assert_eq!(tab.core.shell_session().as_deref(), Some("$4"));
        tab.core.close();
        tab.core.lock().busy = false;
        tab.core.note_clients("ttys001|$6\n", tab.core.epoch(), now + Duration::from_secs(10));
        assert_eq!(tab.core.shell_session().as_deref(), Some("$4"));
    }
}
