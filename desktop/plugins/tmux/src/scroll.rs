//! The wheel over an attached pane: tmux's own copy mode, driven from here.

use std::sync::Arc;
use std::time::{Duration, Instant};

use cordis_plugin::{BoxFuture, Lease, LinkLocation, Wheel, WheelClaim};

use crate::client::client_of;
use crate::state::Core;
use crate::{sessions, wheel};

impl Core {
    pub(crate) fn claim(self: &Arc<Self>, wheel: Wheel) -> WheelClaim {
        let tty = self.surface.tty();
        let (connected, session, known, fresh) = {
            let state = self.lock();
            let fresh = state.shell_checked.elapsed() < wheel::CLIENT_FRESH;
            (state.lease.is_some(), state.shell_session.clone(), state.shell_tty.clone(), fresh)
        };
        // A client learned long ago is asked again before tmux is driven:
        // the shell may have left tmux while no panel watched it closely.
        if fresh && wheel::claims(connected, session.as_deref(), tty.as_deref(), known.as_deref()) {
            return self.claim_known(wheel);
        }
        if !connected {
            return WheelClaim::Pass;
        }
        self.lookup_client();
        let (lookup, session, known, tty) = {
            let state = self.lock();
            (state.lookup, state.shell_session.clone(), state.shell_tty.clone(), self.surface.tty())
        };
        if wheel::holds(true, tty.as_deref(), known.as_deref(), session.as_deref(), lookup) {
            if wheel.lines != 0 {
                self.lock().scroll.notches.add(wheel.lines, wheel.column, wheel.row);
            }
            return WheelClaim::Taken;
        }
        WheelClaim::Pass
    }

    pub(crate) fn claim_known(self: &Arc<Self>, wheel: Wheel) -> WheelClaim {
        let panes = self.lock().scroll.panes.clone();
        if let Some(panes) = panes {
            if self.lock().scroll.panes_at.elapsed() >= wheel::PANE_TTL {
                self.schedule_panes();
            }
            return match wheel::decide(&panes, i32::from(wheel.column), i32::from(wheel.row)) {
                wheel::Target::Report => WheelClaim::Report,
                wheel::Target::Stop | wheel::Target::Ignore => WheelClaim::Taken,
                wheel::Target::Scroll(_) => {
                    if wheel.lines != 0 {
                        self.lock().scroll.notches.add(wheel.lines, wheel.column, wheel.row);
                        self.start_drain();
                    }
                    WheelClaim::Taken
                }
            };
        }
        if wheel.lines != 0 {
            self.lock().scroll.notches.add(wheel.lines, wheel.column, wheel.row);
        }
        self.start_drain();
        WheelClaim::Taken
    }

    pub(crate) fn schedule_panes(self: &Arc<Self>) {
        let (generation, session, lease) = {
            let mut state = self.lock();
            if state.scroll.pane_loading || state.closed {
                return;
            }
            let (Some(session), Some(lease)) = (state.shell_session.clone(), state.lease.clone())
            else {
                return;
            };
            state.scroll.pane_loading = true;
            (state.scroll.pane_generation, session, lease)
        };
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            core.fetch_panes(generation, &session, lease).await;
            let mut state = core.lock();
            if state.scroll.pane_generation == generation {
                state.scroll.pane_loading = false;
            }
        }));
    }

    pub(crate) async fn fetch_panes(&self, generation: u64, session: &str, lease: Arc<dyn Lease>) {
        let Some(command) = wheel::list_command(session) else { return };
        let Ok(text) = sessions::capture(lease.as_ref(), &command).await else { return };
        if self.is_closed()
            || self.lock().scroll.pane_generation != generation
            || self.shell_session().as_deref() != Some(session)
        {
            return;
        }
        if let Some(panes) = wheel::parse(&text) {
            let mut state = self.lock();
            if state.scroll.pane_generation == generation {
                state.scroll.panes = Some(panes);
                state.scroll.panes_at = Instant::now();
            }
        }
    }

    pub(crate) fn start_drain(self: &Arc<Self>) {
        {
            let mut state = self.lock();
            if state.scroll.draining || state.closed {
                return;
            }
            state.scroll.draining = true;
            state.scroll.stop_drain = false;
        }
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            core.drain().await;
            core.lock().scroll.draining = false;
        }));
    }

    pub(crate) async fn drain(self: &Arc<Self>) {
        loop {
            if self.lock().scroll.stop_drain || self.is_closed() {
                break;
            }
            let held = self.coalesce().await;
            if held.lines == 0 || self.lock().scroll.stop_drain || self.is_closed() {
                break;
            }
            self.apply_held(held).await;
        }
    }

    pub(crate) async fn coalesce(&self) -> wheel::Held {
        let mut seen = self.lock().scroll.notches.lines();
        for _ in 0..2 {
            if seen == 0 || self.lock().scroll.stop_drain {
                return wheel::Held::empty();
            }
            self.host.sleep(Duration::from_millis(16)).await;
            if self.lock().scroll.stop_drain {
                return wheel::Held::empty();
            }
            let now = self.lock().scroll.notches.lines();
            if now == seen {
                break;
            }
            seen = now;
        }
        if self.lock().scroll.stop_drain {
            wheel::Held::empty()
        } else {
            self.lock().scroll.notches.take()
        }
    }

    pub(crate) async fn apply_held(self: &Arc<Self>, held: wheel::Held) {
        let Some(panes) = self.panes_now().await else { return };
        match wheel::decide(&panes, i32::from(held.column), i32::from(held.row)) {
            wheel::Target::Ignore | wheel::Target::Stop => {}
            wheel::Target::Report => {
                self.surface.report_wheel(held.lines, held.column, held.row);
            }
            wheel::Target::Scroll(pane) => self.scroll_pane(&pane, held).await,
        }
    }

    pub(crate) async fn panes_now(self: &Arc<Self>) -> Option<Vec<wheel::Pane>> {
        // Read under one guard and release it here: the guard of an `if let`
        // scrutinee lives through the whole block, and `schedule_panes` locks.
        let cached = {
            let state = self.lock();
            state
                .scroll
                .panes
                .clone()
                .map(|panes| (panes, state.scroll.panes_at.elapsed() >= wheel::PANE_TTL))
        };
        if let Some((panes, stale)) = cached {
            if stale {
                self.schedule_panes();
            }
            return Some(panes);
        }
        let (session, lease, generation) = {
            let state = self.lock();
            (state.shell_session.clone()?, state.lease.clone()?, state.scroll.pane_generation)
        };
        self.fetch_panes(generation, &session, lease).await;
        self.lock().scroll.panes.clone()
    }

    pub(crate) async fn directory_at(
        &self,
        lease: &dyn Lease,
        at: &LinkLocation,
    ) -> Option<String> {
        if let Some(tty) = self.surface.tty() {
            let session = client_of(lease, &tty).await.ok()??;
            let entries = pane_directories(lease, &session).await?;
            return Some(wheel::cell(&entries, at)?.entry.directory.clone());
        }

        // An SSH shell may not have a known tty. Match the row in tmux
        // before adopting a directory from an attached session.
        if at.fragment.trim().is_empty() {
            return None;
        }
        let listed = sessions::capture(lease, sessions::LIST_SESSIONS).await.ok()?;
        let attached: Vec<_> = sessions::assemble(&listed, "")
            .ok()?
            .into_iter()
            .filter(|session| session.attached)
            .collect();
        if attached.len() > 8 {
            return None;
        }
        let mut found = None;
        for session in attached {
            let Some(entries) = pane_directories(lease, &session.id).await else { continue };
            let Some(cell) = wheel::cell(&entries, at) else { continue };
            let command = wheel::capture_line(&cell.entry.pane.id, cell.row)?;
            let line = sessions::capture(lease, &command).await.ok()?;
            if !line.contains(&at.fragment) {
                continue;
            }
            if found.as_ref().is_some_and(|path| path != &cell.entry.directory) {
                return None;
            }
            found = Some(cell.entry.directory.clone());
        }
        found
    }

    /// Where the pane tmux shows in this terminal is working: the active
    /// pane of the session its shell is a client of — asked by its tty
    /// when that is known, since the client may have switched sessions.
    pub(crate) async fn active_directory(&self, lease: &dyn Lease) -> Option<String> {
        let session = match self.surface.tty() {
            Some(tty) => client_of(lease, &tty).await.ok()??,
            None => self.shell_session()?,
        };
        let entries = pane_directories(lease, &session).await?;
        entries.into_iter().find(|entry| entry.pane.active).map(|entry| entry.directory)
    }

    pub(crate) async fn scroll_pane(&self, pane: &str, held: wheel::Held) {
        let Some(built) = wheel::scroll_command(pane, held.lines) else { return };
        if let Some(rest) = held.lines.checked_sub(built.applied)
            && rest != 0
        {
            self.lock().scroll.notches.add(rest, held.column, held.row);
        }
        if self.lock().scroll.stop_drain {
            return;
        }
        let Some(lease) = self.lease() else { return };
        match sessions::capture(lease.as_ref(), &built.text).await {
            Ok(_) => {
                if built.applied > 0 {
                    self.lock().scroll.copied.insert(pane.to_owned());
                }
            }
            Err(_) if built.applied > 0 => {
                self.hold();
                self.note_shell(None, None);
            }
            Err(_) => {
                self.lock().scroll.copied.remove(pane);
            }
        }
    }

    pub(crate) fn restore_input(&self) -> BoxFuture<()> {
        let (panes, lease) = {
            let mut state = self.lock();
            state.scroll.stop_drain = true;
            state.scroll.notches = wheel::Notches::default();
            let panes: Vec<String> = state.scroll.copied.iter().cloned().collect();
            state.scroll.copied.clear();
            (panes, state.lease.clone())
        };
        let Some(lease) = lease else { return Box::pin(async {}) };
        Box::pin(async move {
            for pane in panes {
                if let Some(command) = wheel::cancel(&pane) {
                    let _ = sessions::capture(lease.as_ref(), &command).await;
                }
            }
        })
    }
}

async fn pane_directories(lease: &dyn Lease, session: &str) -> Option<Vec<wheel::Directory>> {
    let command = wheel::directories_command(session)?;
    let text = sessions::capture(lease, &command).await.ok()?;
    wheel::parse_directories(&text)
}

#[cfg(test)]
mod tests {
    use cordis_plugin::Attachment;
    use cordis_plugin::testing::{Blank, FakeHost, FakeLease, block_on};

    use super::*;
    use crate::clients;
    use crate::fixtures::opened;

    #[test]
    fn known_panes_answer_without_taking_the_state_lock_twice() {
        let host = Arc::new(FakeHost::default());
        let (_, tab) = opened("lab", &host, None, Blank::shared());
        let core = Arc::clone(&tab.core);
        {
            let mut state = core.lock();
            state.scroll.panes = Some(Vec::new());
            // Stale, so the refresh path that locks again is taken as well.
            state.scroll.panes_at = Instant::now() - wheel::PANE_TTL * 2;
        }
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sent.send(block_on(core.panes_now()).map(|panes| panes.len()));
        });
        let answered = received.recv_timeout(Duration::from_secs(2));
        if answered.is_err() {
            // Dropping the tab would wait on the same stuck lock.
            std::mem::forget(tab);
        }
        assert_eq!(answered, Ok(Some(0)), "panes_now deadlocked on the state lock");
    }

    /// The watch reads a host's clients rarely while no panel is shown, so
    /// a client known from then may have left tmux: the wheel asks first.
    #[test]
    fn a_client_known_long_ago_is_asked_again_before_the_wheel_drives_tmux() {
        let host = Arc::new(FakeHost::default());
        let surface = Blank::shared();
        let (_, mut tab) = opened("lab", &host, Some(FakeLease::new()), surface.clone());
        *surface.tty.lock().unwrap() = Some("/dev/ttys004".into());
        tab.core.note_shell(Some("/dev/ttys004".into()), Some("$1".into()));
        let wheel = || Wheel { lines: -3, column: 1, row: 1 };

        assert_eq!(tab.wheel(wheel()), WheelClaim::Taken);
        assert!(!tab.core.lock().lookup, "a fresh client is driven without asking");
        // A FakeHost runs no drain: what that wheel held is still there.
        tab.core.lock().scroll.notches.take();

        tab.core.lock().shell_checked = Instant::now() - wheel::CLIENT_FRESH * 2;
        assert_eq!(tab.wheel(wheel()), WheelClaim::Taken);
        let state = tab.core.lock();
        assert!(state.lookup, "a stale client is asked about");
        assert_eq!(state.scroll.notches.lines(), -3, "and the wheel is held until it answers");
    }

    /// The file browser's "where the terminal works", inside tmux: the
    /// pane tmux shows, not where the shell was when it started tmux.
    #[test]
    fn the_working_directory_is_the_active_tmux_pane_s() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let surface = Blank::shared();
        let (_, tab) = opened("lab", &host, Some(lease.clone()), surface.clone());
        let layout =
            "%0|0|0|30|9|0|0|0|0|0|9|top|on|/left\n%1|31|0|49|9|0|0|0|1|0|9|top|on|/right pane\n";
        let directory = || block_on(tab.working_directory().unwrap());
        lease.respond(&wheel::directories_command("$1").unwrap(), layout);

        // By its tty: the session its client shows now.
        lease.respond(clients::LIST, "/dev/ttys004|$1\n");
        *surface.tty.lock().unwrap() = Some("/dev/ttys004".into());
        assert_eq!(directory().as_deref(), Some("/right pane"));

        // A shell that is no tmux client: tmux knows nothing of it.
        lease.respond(clients::LIST, "/dev/ttys009|$1\n");
        assert_eq!(directory(), None);

        // No tty yet: the session its shell was last seen a client of.
        *surface.tty.lock().unwrap() = None;
        assert_eq!(directory(), None);
        tab.core.lock().shell_session = Some("$1".into());
        assert_eq!(directory().as_deref(), Some("/right pane"));
    }

    #[test]
    fn opening_a_relative_link_uses_the_tmux_pane_that_drew_it() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let surface = Blank::shared();
        let (_, tab) = opened("lab", &host, Some(lease.clone()), surface.clone());
        let layout =
            "%0|0|0|30|9|0|0|0|1|0|9|top|on|/left\n%1|31|0|49|9|0|0|0|0|0|9|top|on|/right\n";
        let position = LinkLocation {
            row: 3,
            column: 42,
            fragment: "./figures/plot.png".into(),
            alternate_screen: true,
        };
        let directory = || block_on(tab.link_directory(&position).unwrap());
        let panes = wheel::directories_command("$1").unwrap();
        lease.respond(&panes, layout);
        lease.respond(clients::LIST, "/dev/ttys004|$1\n");
        *surface.tty.lock().unwrap() = Some("/dev/ttys004".into());
        assert_eq!(directory().as_deref(), Some("/right"));
        assert_eq!(lease.commands(), [clients::LIST, &panes]);

        *surface.tty.lock().unwrap() = None;
        lease.respond(sessions::LIST_SESSIONS, "$1|1|running\n");
        let capture = wheel::capture_line("%1", 2).unwrap();
        lease.respond(&capture, "Wrote ./figures/plot.png\n");
        assert_eq!(directory().as_deref(), Some("/right"));
        lease.respond(&capture, "Different line\n");
        assert_eq!(directory(), None);
    }
}
