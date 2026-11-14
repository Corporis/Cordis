//! tmux on a terminal: the session is whatever tmux draws in that terminal.
//!
//! Choosing one types `tmux attach-session` into a free shell, or
//! `switch-client` when the shell is already a client. Nothing here draws
//! a pane of its own, and closing the tab does not kill the session.
//!
//! Every terminal on one host shares the last list, so a shell beside a
//! client is not an empty server. A session id is counted per server:
//! one host's `$0` is not another's.

mod actions;
mod attach;
mod client;
mod clients;
mod commands;
mod foreground;
mod menu;
mod panel;
mod scroll;
mod sessions;
mod shared;
mod state;
mod wheel;

use std::sync::Arc;

use tether_plugin::{
    Accessory, Attachment, BoxFuture, Command, Lease, LinkLocation, Mark, Metadata, Offer, Panel,
    PanelEvent, Plugin, Tab, Wheel, WheelClaim,
};

use panel::catalog;
use shared::Shared;
use state::Core;

pub const ID: &str = "dev.tether.tmux";
const SYMBOL: &str = "rectangle.3.offgrid";

pub struct Tmux {
    shared: Arc<Shared>,
}

impl Default for Tmux {
    fn default() -> Self {
        Self { shared: Arc::new(Shared::default()) }
    }
}

impl Plugin for Tmux {
    fn metadata(&self) -> Metadata {
        Metadata {
            id: ID.into(),
            name: "tmux".into(),
            symbol: SYMBOL.into(),
            summary: "Persistent sessions, in the terminal itself.".into(),
        }
    }

    fn accessory(&self) -> Option<Accessory> {
        Some(Accessory { symbol: SYMBOL.into(), name: "tmux sessions".into() })
    }

    fn attach(&self, tab: Tab) -> Box<dyn Attachment> {
        Box::new(self.open(tab))
    }

    /// The host stops the watch tasks with the plugin. What they kept goes
    /// too, so the next terminal on a host starts its watch again.
    fn deactivate(&self) {
        let mut book = self.shared.lock();
        book.watching.clear();
        book.panes.clear();
    }

    fn commands(&self) -> Vec<Command> {
        catalog()
    }

    /// Every pane's device: a pane is the size of the client that shows
    /// it, so the host's size match ties on it. `None` when tmux did not
    /// answer, so a missing server is not an empty pane list.
    fn reserved_terminals(&self, lease: Arc<dyn Lease>) -> BoxFuture<Option<Vec<String>>> {
        Box::pin(async move {
            let output = lease.execute(sessions::PANE_TTYS.to_owned()).await.ok()?;
            (output.status == Some(0)).then(|| {
                String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
        })
    }
}

impl Tmux {
    pub(crate) fn open(&self, tab: Tab) -> TmuxTab {
        let core = Arc::new(Core::new(tab, Arc::clone(&self.shared)));
        self.shared.register(&core);
        if core.has_lease() {
            self.shared.ensure_watch(Arc::clone(&core));
        }
        TmuxTab { core }
    }
}

struct TmuxTab {
    core: Arc<Core>,
}

impl Attachment for TmuxTab {
    fn shown_terminals(&self) -> Vec<String> {
        let Some(session) = self.core.shell_session() else { return Vec::new() };
        self.core
            .shared
            .lock()
            .panes
            .get(&self.core.host_id)
            .into_iter()
            .flatten()
            .filter(|pane| pane.session == session)
            .map(|pane| pane.tty.clone())
            .collect()
    }

    fn claim_terminal(&self, terminal: &str) -> bool {
        self.core.claim_terminal(terminal)
    }

    fn handoff_state(&self) -> Option<Vec<u8>> {
        let state = self.core.lock();
        let id = state.shell_session.as_deref()?;
        let name = if state.shell_name.is_empty() {
            &state.sessions.iter().find(|session| session.id == id)?.name
        } else {
            &state.shell_name
        };
        serde_json::to_vec(&serde_json::json!({"sessionID":id,"sessionName":name})).ok()
    }

    fn accept_handoff(&mut self, data: &[u8]) {
        let Ok(saved) = serde_json::from_slice::<serde_json::Value>(data) else { return };
        let (Some(id), Some(name)) = (saved["sessionID"].as_str(), saved["sessionName"].as_str())
        else {
            return;
        };
        let (id, name) = (id.to_owned(), name.to_owned());
        let core = self.core.clone();
        self.core.host.spawn(Box::pin(async move {
            let Some(lease) = core.lease() else { return };
            let Ok(sessions) = sessions::load(&*lease).await else { return };
            if let Some(session) =
                sessions.into_iter().find(|session| session.id == id && session.name == name)
                && core.shared.owner(&core.host_id, &id).is_none()
                && !core.is_closed()
            {
                core.choose(session, None);
            }
        }));
    }

    fn inspector(&self) -> Panel {
        if !self.core.showing() { Panel::default() } else { self.core.panel() }
    }

    fn event(&mut self, event: PanelEvent) {
        self.core.event(event);
    }

    fn shown(&mut self, on: bool) {
        if self.core.set_showing(on) && on {
            self.core.refresh();
        }
    }

    fn connection_changed(&mut self, lease: Option<Arc<dyn Lease>>) {
        self.core.connection_changed(lease);
    }

    fn close(&mut self) {
        self.core.close();
    }

    fn mark(&self) -> Option<Mark> {
        self.core.mark()
    }

    fn commands(&self) -> Vec<Offer> {
        self.core.offers()
    }

    fn command(&mut self, id: &str) {
        self.core.command(id);
    }

    fn wheel(&mut self, wheel: Wheel) -> WheelClaim {
        self.core.claim(wheel)
    }

    fn link_directory(&self, at: &LinkLocation) -> Option<BoxFuture<Option<String>>> {
        if !at.alternate_screen && self.core.shell_session().is_none() {
            return None;
        }
        let lease = self.core.lease()?;
        let core = self.core.clone();
        let at = at.clone();
        Some(Box::pin(async move {
            let directory = core.directory_at(lease.as_ref(), &at).await?;
            (!core.is_closed() && core.lease().is_some_and(|current| current.id() == lease.id()))
                .then_some(directory)
        }))
    }

    fn input_waits(&self) -> bool {
        !self.core.lock().scroll.copied.is_empty()
    }

    fn restore_input(&mut self) -> BoxFuture<()> {
        self.core.restore_input()
    }
}

impl Drop for TmuxTab {
    fn drop(&mut self) {
        self.core.close();
    }
}

#[cfg(test)]
mod fixtures {
    use std::sync::Arc;

    use tether_plugin::testing::{Blank, FakeHost, FakeLease};
    use tether_plugin::{Lease, Tab};

    use crate::sessions::Session;
    use crate::{Tmux, TmuxTab};

    pub(crate) fn info(id: &str, name: &str) -> Session {
        Session { id: id.into(), name: name.into(), attached: false, windows: Vec::new() }
    }

    pub(crate) fn opened(
        host_id: &str,
        host: &Arc<FakeHost>,
        lease: Option<Arc<FakeLease>>,
        surface: Arc<Blank>,
    ) -> (Tmux, TmuxTab) {
        let plugin = Tmux::default();
        let tab = plugin.open(Tab {
            host_id: host_id.into(),
            host_label: "lab".into(),
            lease: lease.map(|lease| lease as Arc<dyn Lease>),
            host: host.clone(),
            surface,
            files: None,
        });
        (plugin, tab)
    }

    pub(crate) fn names(sessions: &[Session]) -> Vec<&str> {
        sessions.iter().map(|session| session.name.as_str()).collect()
    }
}
