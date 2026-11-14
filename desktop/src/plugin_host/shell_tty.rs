//! A remote tab's shell tty, looked up when a plugin asks for it (the Mac
//! `SessionModel.terminalNameForPlugin` and `ensureShellTTY`).
//!
//! What is found is kept for the session it was found on; a miss is asked
//! again no sooner than [`RETRY`], because the plugin asking polls for a few
//! seconds and a longer gap used to expire before the next look finished.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{AsyncWindowContext, WeakEntity};
use tether_desktop::shell_tty;
use tether_desktop::split::PaneId;
use tether_desktop::sync::lock;
use tether_ffi::{CancellationToken, RemoteConnection};
use tether_plugin::BoxFuture;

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
    /// The lease the answer is for: a redial is another shell.
    lease: u64,
    tty: Option<String>,
    looking: bool,
    missed: Option<Instant>,
}

/// Every terminal's looked-up tty.
#[derive(Default)]
pub(crate) struct ShellTtys(Mutex<HashMap<PaneId, Look>>);

impl ShellTtys {
    pub(super) fn ask(&self, pane: PaneId, lease: u64) -> Ask {
        let mut looks = lock(&self.0);
        let look = looks.entry(pane).or_default();
        if look.lease != lease {
            *look = Look { lease, ..Look::default() };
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

    fn found(&self, pane: PaneId, lease: u64, tty: Option<String>) {
        let mut looks = lock(&self.0);
        let Some(look) = looks.get_mut(&pane).filter(|look| look.lease == lease) else { return };
        look.looking = false;
        match tty {
            Some(tty) => {
                look.tty = Some(tty);
                look.missed = None;
            }
            None => look.missed = Some(Instant::now()),
        }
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
    /// Looks for `pane`'s shell tty on its connection, with every enabled
    /// plugin naming the panes it shows there.
    fn find_shell_tty(&mut self, pane: PaneId) {
        let ttys = Arc::clone(&self.plugins.shell_ttys);
        let Some(session) = self.panes.get(&pane).map(|pane| pane.session.clone()) else {
            ttys.forget(pane);
            return;
        };
        let Some(connection) = session.connection() else {
            ttys.forget(pane);
            return;
        };
        let lease = connection.lease_id();
        let frame = session.frame();
        let size = (clamp(frame.columns), clamp(frame.rows));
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
            let tty = find(&connection, size, reserved).await;
            ttys.found(pane, lease, tty);
        });
    }
}

fn clamp(value: u32) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

/// `ShellTTY.find`: the sibling pty, by size when there are several, and
/// without the plugins' panes when size cannot tell. `None` is "not
/// known", never a guess.
async fn find(
    connection: &RemoteConnection,
    (columns, rows): (u16, u16),
    reserved: Vec<BoxFuture<Option<Vec<String>>>>,
) -> Option<String> {
    let listed = connection
        .execute(shell_tty::LIST_COMMAND.to_owned(), CancellationToken::new())
        .await
        .ok()?;
    let found = shell_tty::candidates(&String::from_utf8_lossy(&listed.stdout));
    if found.len() <= 1 {
        return found.into_iter().next();
    }
    let mut sizes = Vec::new();
    if let Some(command) = shell_tty::size_command(&found)
        && let Ok(sized) = connection.execute(command, CancellationToken::new()).await
    {
        sizes = shell_tty::parse_sizes(&String::from_utf8_lossy(&sized.stdout));
        if let Some(chosen) = shell_tty::choose(&found, &sizes, columns, rows) {
            return Some(chosen);
        }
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
    fn a_tty_is_looked_for_once_kept_for_its_lease_and_a_miss_waits() {
        let ttys = ShellTtys::default();
        let pane = PaneId(1);
        assert!(matches!(ttys.ask(pane, 7), Ask::Look));
        assert!(matches!(ttys.ask(pane, 7), Ask::Wait), "one look at a time");
        ttys.found(pane, 7, None);
        assert!(matches!(ttys.ask(pane, 7), Ask::Wait), "a miss is not asked again at once");
        ttys.found(pane, 7, Some("/dev/pts/5".into()));
        assert!(matches!(ttys.ask(pane, 7), Ask::Known(tty) if tty == "/dev/pts/5"));
        // A redial is another shell: its tty is looked for again.
        assert!(matches!(ttys.ask(pane, 8), Ask::Look));
        ttys.found(pane, 7, Some("/dev/pts/9".into()));
        assert!(matches!(ttys.ask(pane, 8), Ask::Wait), "an answer for the old lease is dropped");
    }
}
