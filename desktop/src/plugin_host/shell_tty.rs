//! A remote tab's shell tty, looked up when a plugin asks for it.
//!
//! What is found is kept for the session it was found on; a miss is asked
//! again no sooner than [`RETRY`], because the plugin asking polls for a few
//! seconds and a longer gap used to expire before the next look finished.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cordis_core::Connection;
use cordis_desktop_core::shell_tty;
use cordis_desktop_core::split::PaneId;
use cordis_desktop_core::sync::lock;
use cordis_plugin::BoxFuture;
use gpui::{AsyncWindowContext, WeakEntity};

use crate::workspace::Desktop;

/// How soon a miss is looked for again.
const RETRY: Duration = Duration::from_millis(400);
/// How long after the ask the look starts: the shell a new tab started
/// has to be in the process table.
const SETTLE: Duration = Duration::from_millis(200);

/// What a surface is told when it asks.
pub(super) enum Ask {
    Known(String),
    /// Not known: look now. The surface asks the window to.
    Look,
    /// Being looked for, or just missed.
    Wait,
}

#[derive(Default)]
struct Look {
    /// The session the answer is for: a redial is another shell, on another
    /// tty, though its lease may have the name the last one had.
    session: u64,
    tty: Option<String>,
    looking: bool,
    missed: Option<Instant>,
}

/// Every terminal's looked-up tty.
#[derive(Default)]
pub(crate) struct ShellTtys(Mutex<HashMap<PaneId, Look>>);

impl ShellTtys {
    pub(super) fn ask(&self, pane: PaneId, session: u64) -> Ask {
        let mut looks = lock(&self.0);
        let look = looks.entry(pane).or_default();
        if look.session != session {
            *look = Look { session, ..Look::default() };
        }
        if let Some(tty) = &look.tty {
            return Ask::Known(tty.clone());
        }
        if look.looking || look.missed.is_some_and(|at| at.elapsed() < RETRY) {
            return Ask::Wait;
        }
        look.looking = true;
        Ask::Look
    }

    fn found(&self, pane: PaneId, session: u64, tty: Option<String>) {
        let mut looks = lock(&self.0);
        let Some(look) = looks.get_mut(&pane).filter(|look| look.session == session) else {
            return;
        };
        look.looking = false;
        match tty {
            Some(tty) => {
                look.tty = Some(tty);
                look.missed = None;
            }
            None => look.missed = Some(Instant::now()),
        }
    }

    /// The tty `session` is known by on `pane`.
    pub(super) fn known(&self, pane: PaneId, session: u64) -> Option<String> {
        lock(&self.0).get(&pane).filter(|look| look.session == session)?.tty.clone()
    }

    pub(crate) fn forget(&self, pane: PaneId) {
        lock(&self.0).remove(&pane);
    }
}

pub(super) fn answer_find(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    pane: PaneId,
) -> bool {
    this.update_in(cx, |this, _, _| this.find_shell_tty(pane)).is_ok()
}

impl Desktop {
    /// Starts looking for `pane`'s remote shell tty unless it is known or
    /// being looked for, as a surface asking for it does.
    pub(crate) fn ask_shell_tty(&mut self, pane: PaneId, session: &cordis_core::TerminalSession) {
        if session.terminal_name().is_some() || session.local_process_id().is_some() {
            return;
        }
        if matches!(self.plugins.shell_ttys.ask(pane, session.id()), Ask::Look) {
            self.find_shell_tty(pane);
        }
    }

    /// Looks for `pane`'s shell tty on its connection, with every enabled
    /// plugin naming the panes it shows there.
    fn find_shell_tty(&mut self, pane: PaneId) {
        let ttys = Arc::clone(&self.plugins.shell_ttys);
        let Some(session) = self.terminals.live(pane).map(|pane| pane.session.clone()) else {
            ttys.forget(pane);
            return;
        };
        let Some(connection) = session.connection() else {
            ttys.forget(pane);
            return;
        };
        let (id, lease) = (session.id(), connection.lease_id());
        let marker = self.terminals.get(pane).and_then(|terminal| terminal.marker.clone());
        // Another terminal's shell on this connection is not this one's,
        // whatever its size.
        let taken: Vec<String> = self
            .terminals
            .lives()
            .filter(|(other, _)| *other != pane)
            .filter(|(_, live)| {
                live.session.connection().is_some_and(|theirs| theirs.lease_id() == lease)
            })
            .filter_map(|(other, live)| ttys.known(other, live.session.id()))
            .collect();
        let reserved: Vec<BoxFuture<Option<Vec<String>>>> = match super::surface::lease(&session) {
            Some(plugin_lease) => self
                .plugins
                .enabled()
                .into_iter()
                .map(|plugin| plugin.reserved_terminals(Arc::clone(&plugin_lease)))
                .collect(),
            None => Vec::new(),
        };
        self.runtime.spawn(async move {
            tokio::time::sleep(SETTLE).await;
            // The first layout resizes the shell after attachment.
            let size = session.size();
            let mark = marker.as_deref();
            let tty = find(&connection, mark, (size.columns, size.rows), &taken, reserved).await;
            ttys.found(pane, id, tty);
        });
    }
}

/// `ShellTTY.find`: the shell started with `marker`, when the server kept
/// it; otherwise the sibling pty of this size that is no other terminal's,
/// and without the plugins' panes when size cannot tell. `None` is "not
/// known", never a guess.
async fn find(
    connection: &Connection,
    marker: Option<&str>,
    (columns, rows): (u16, u16),
    taken: &[String],
    reserved: Vec<BoxFuture<Option<Vec<String>>>>,
) -> Option<String> {
    let command = marker.and_then(shell_tty::marked_command);
    let listed =
        connection.execute(command.as_deref().unwrap_or(shell_tty::LIST_COMMAND)).await.ok()?;
    let listed = String::from_utf8_lossy(&listed.stdout);
    if let Some(tty) = shell_tty::marked(&listed) {
        return Some(tty);
    }
    let found = shell_tty::candidates(&listed);
    let found = shell_tty::excluding(&found, taken);
    // The listing sized its siblings' terminals; a candidate further off is
    // sized with a second command.
    let mut sizes = shell_tty::listed_sizes(&listed);
    let missing = found.iter().any(|tty| !sizes.iter().any(|(sized, ..)| sized == tty));
    if missing {
        sizes.clear();
        if let Some(command) = shell_tty::size_command(&found)
            && let Ok(sized) = connection.execute(&command).await
        {
            sizes = shell_tty::parse_sizes(&String::from_utf8_lossy(&sized.stdout));
        }
    }
    if let Some(chosen) = shell_tty::choose(&found, &sizes, columns, rows) {
        return Some(chosen);
    }
    // The only one is this shell's, unless it is another size: then this
    // shell is not in the table yet, and that one is somebody else's.
    if found.len() <= 1 {
        return found.into_iter().next().filter(|_| sizes.is_empty());
    }
    // A pane is the size of the client showing it, so the two tie and this
    // shell's pty is never chosen. The pane is not this terminal. Nobody
    // answering is not an empty list: nothing is guessed then.
    let mut answered = false;
    let mut panes = Vec::new();
    for listing in reserved {
        if let Some(listed) = listing.await {
            answered = true;
            panes.extend(listed);
        }
    }
    if !answered {
        return None;
    }
    let remaining = shell_tty::excluding(&found, &panes);
    if remaining.len() == 1 {
        return remaining.into_iter().next();
    }
    shell_tty::choose(&remaining, &sizes, columns, rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tty_is_looked_for_once_kept_for_its_session_and_a_miss_waits() {
        let ttys = ShellTtys::default();
        let pane = PaneId(1);
        assert!(matches!(ttys.ask(pane, 7), Ask::Look));
        assert!(matches!(ttys.ask(pane, 7), Ask::Wait), "one look at a time");
        ttys.found(pane, 7, None);
        assert!(matches!(ttys.ask(pane, 7), Ask::Wait), "a miss is not asked again at once");
        ttys.found(pane, 7, Some("/dev/pts/5".into()));
        assert!(matches!(ttys.ask(pane, 7), Ask::Known(tty) if tty == "/dev/pts/5"));
        assert_eq!(ttys.known(pane, 7).as_deref(), Some("/dev/pts/5"));
        assert_eq!(ttys.known(pane, 8), None);
        // A redial is another shell: its tty is looked for again.
        assert!(matches!(ttys.ask(pane, 8), Ask::Look));
        ttys.found(pane, 7, Some("/dev/pts/9".into()));
        assert!(matches!(ttys.ask(pane, 8), Ask::Wait), "an answer for the old session is dropped");
    }
}
