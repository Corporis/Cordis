//! What every terminal on one host shares: the last list and the watch.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use cordis_plugin::Host;

use crate::clients;
use crate::sessions::Session;
use crate::state::{Core, Resume};

/// How often a host's clients and panes are read while a tmux panel on it
/// is shown, and how often the watch wakes to see whether one is.
const SHOWN: Duration = Duration::from_secs(1);
/// How often while none is. Each read runs `tmux` on the far side, often a
/// login node others share; a hidden list is not worth a process a second.
/// What needs the answer sooner asks for it: the panel when it opens, the
/// wheel and a link for their own terminal. A tab's mark and its panes'
/// sizes catch up this late.
const HIDDEN: Duration = Duration::from_secs(30);
/// The longest a failed read waits before the next, while shown.
const RETRY_CAP: Duration = Duration::from_secs(15);
/// How long a session handed to the next new tab on its host waits for it.
/// A tab opened by hand much later is a plain shell.
const HANDOFF: Duration = Duration::from_secs(15);

/// How long the watch waits between reads: `retry` while a panel is shown,
/// which grows after a failure, and never less than [`HIDDEN`] otherwise.
fn due(showing: bool, retry: Duration) -> Duration {
    if showing { retry } else { retry.max(HIDDEN) }
}

pub(crate) struct Shared {
    book: Mutex<Book>,
}

impl Default for Shared {
    fn default() -> Self {
        Self { book: Mutex::new(Book::default()) }
    }
}

#[derive(Default)]
pub(crate) struct Book {
    tabs: Vec<Weak<Core>>,
    sessions: HashMap<String, Vec<Session>>,
    pub(crate) watching: BTreeSet<String>,
    pub(crate) panes: HashMap<String, Vec<clients::PaneTarget>>,
    /// Per host, the session a busy terminal asked a new tab to attach.
    handoff: HashMap<String, (Resume, Instant)>,
}

impl Shared {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn register(&self, core: &Arc<Core>) {
        let mut book = self.lock();
        book.tabs.retain(|tab| tab.upgrade().is_some());
        book.tabs.push(Arc::downgrade(core));
    }

    /// The next tab opened on `host` attaches `session` on its first read.
    pub(crate) fn hand_off(&self, host: &str, session: Resume) {
        self.lock().handoff.insert(host.to_owned(), (session, Instant::now()));
    }

    /// What [`Self::hand_off`] left for a tab just opened on `host`, once.
    pub(crate) fn take_handoff(&self, host: &str) -> Option<Resume> {
        let (session, at) = self.lock().handoff.remove(host)?;
        (at.elapsed() < HANDOFF).then_some(session)
    }

    pub(crate) fn remembered(&self, host: &str) -> Vec<Session> {
        self.lock().sessions.get(host).cloned().unwrap_or_default()
    }

    pub(crate) fn remember(&self, host: &str, sessions: Vec<Session>) {
        self.lock().sessions.insert(host.to_owned(), sessions);
    }

    pub(crate) fn owner(&self, host: &str, session: &str) -> Option<Arc<Core>> {
        self.lock()
            .tabs
            .iter()
            .filter_map(Weak::upgrade)
            .find(|core| core.host_id == host && !core.is_closed() && core.shell_is(session))
    }

    fn live(&self, host: &str) -> Vec<Arc<Core>> {
        self.lock()
            .tabs
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|core| core.host_id == host && !core.is_closed() && core.has_lease())
            .collect()
    }

    /// One list per host. The task sleeps before it asks, so a snapshot that
    /// polls the task once never runs tmux.
    pub(crate) fn ensure_watch(self: &Arc<Self>, core: Arc<Core>) {
        let host_id = core.host_id.clone();
        {
            let mut book = self.lock();
            if book.watching.contains(&host_id) || !core.has_lease() {
                return;
            }
            book.watching.insert(host_id.clone());
        }
        let shared = Arc::clone(self);
        let host = Arc::clone(&core.host);
        let watching = Arc::clone(&host);
        host.spawn(Box::pin(async move { shared.watch(host_id, watching).await }));
    }

    async fn watch(self: Arc<Self>, host_id: String, host: Arc<dyn Host>) {
        let mut retry = SHOWN;
        let mut waited = Duration::ZERO;
        loop {
            host.sleep(SHOWN).await;
            waited += SHOWN;
            let live = self.live(&host_id);
            if live.is_empty() {
                {
                    let mut book = self.lock();
                    book.watching.remove(&host_id);
                    book.panes.remove(&host_id);
                }
                if let Some(core) = self.live(&host_id).into_iter().next() {
                    self.ensure_watch(core);
                }
                return;
            }
            let showing = live.iter().any(|core| core.showing());
            if waited < due(showing, retry) {
                continue;
            }
            let Some(lease) = live.iter().find(|core| !core.busy()).and_then(|core| core.lease())
            else {
                continue;
            };
            waited = Duration::ZERO;
            let epochs: Vec<_> = live
                .into_iter()
                .map(|core| {
                    let epoch = core.epoch();
                    (core, epoch)
                })
                .collect();
            let listed = match lease.execute(clients::WATCH.to_owned()).await {
                Ok(output) => clients::listing(output.status, &output.stdout, &output.stderr),
                Err(_) => None,
            };
            let Some(listed) = listed else {
                if self.lock().panes.remove(&host_id).is_some() {
                    host.refresh();
                }
                retry = (retry * 2).min(RETRY_CAP);
                continue;
            };
            let (listed, panes) = clients::watch(&listed);
            let changed = {
                let mut book = self.lock();
                if book.panes.get(&host_id) == Some(&panes) {
                    false
                } else {
                    book.panes.insert(host_id.clone(), panes);
                    true
                }
            };
            retry = SHOWN;
            let now = Instant::now();
            for (core, epoch) in epochs {
                core.note_clients(&listed, epoch, now);
            }
            if changed {
                host.refresh();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use cordis_plugin::testing::{Blank, FakeHost, FakeLease};
    use cordis_plugin::{Lease, Plugin, Tab};

    use super::*;
    use crate::Tmux;
    use crate::fixtures::opened;

    #[test]
    fn a_plugin_enabled_again_watches_its_hosts_again() {
        let host = Arc::new(FakeHost::default());
        let plugin = Tmux::default();
        let open = || {
            plugin.open(Tab {
                host_id: "lab".into(),
                host_label: "lab".into(),
                lease: Some(FakeLease::new() as Arc<dyn Lease>),
                host: host.clone(),
                surface: Blank::shared(),
                files: None,
            })
        };
        let first = open();
        // The watch, and the list read a connected tab starts.
        assert_eq!(host.spawned.load(Ordering::SeqCst), 2);
        plugin.shared.lock().panes.insert("lab".into(), Vec::new());
        // Disabling stops the watch task without running it to its end.
        first.core.close();
        plugin.deactivate();
        assert!(plugin.shared.lock().panes.is_empty());
        let _second = open();
        // Watched again, and read again.
        assert_eq!(host.spawned.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn a_hidden_list_is_read_lazily() {
        assert_eq!(due(true, SHOWN), SHOWN);
        assert_eq!(due(true, RETRY_CAP), RETRY_CAP);
        assert_eq!(due(false, SHOWN), HIDDEN);
        assert!(due(false, RETRY_CAP) >= HIDDEN);
        assert!(
            HIDDEN >= Duration::from_secs(30),
            "a hidden list runs tmux at most twice a minute"
        );
    }

    #[test]
    fn a_closed_tab_no_longer_owns_its_session() {
        let host = Arc::new(FakeHost::default());
        let (plugin, first) = opened("lab", &host, None, Blank::shared());
        first.core.set_shell("$1");
        assert!(plugin.shared.owner("lab", "$1").is_some());
        first.core.close();
        assert!(plugin.shared.owner("lab", "$1").is_none());
    }
}
