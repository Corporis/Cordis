//! What every terminal on one host shares: the last list and the watch.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use cordis_plugin::Host;

use crate::clients;
use crate::listen::{self, Heard};
use crate::locate::{self, Place};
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
/// The first wait after a listen failed, and the longest: a host without
/// tmux, or with one too old for hooks, is asked again rarely.
const LISTEN_RETRY: Duration = Duration::from_secs(2);
const LISTEN_RETRY_CAP: Duration = Duration::from_secs(60);
/// The least time between two reads the hooks asked for, so a server that
/// signals without pause is not read back to back.
const LISTEN_GAP: Duration = Duration::from_millis(250);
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
    /// Hosts whose panes are being read for a terminal not among them.
    looking: BTreeSet<String>,
    /// Per host, the session a busy terminal asked a new tab to attach.
    handoff: HashMap<String, (Resume, Instant)>,
    /// The plugin's own storage, as the first tab brought it.
    host: Option<Arc<dyn Host>>,
    /// Per connection, where its tmux was found (`locate`).
    places: HashMap<u64, Place>,
}

impl Book {
    /// What the plugin's tasks, now stopped, read or were reading.
    pub(crate) fn forget_reads(&mut self) {
        self.watching.clear();
        self.looking.clear();
        self.panes.clear();
    }
}

impl Shared {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn register(&self, core: &Arc<Core>) {
        let mut book = self.lock();
        book.tabs.retain(|tab| tab.upgrade().is_some());
        book.tabs.push(Arc::downgrade(core));
        book.host.get_or_insert_with(|| Arc::clone(&core.host));
    }

    /// Where tmux was found on connection `lease`, once looked for.
    pub(crate) fn place(&self, lease: u64) -> Option<Place> {
        self.lock().places.get(&lease).cloned()
    }

    pub(crate) fn set_place(&self, lease: u64, place: Place) {
        self.lock().places.insert(lease, place);
    }

    /// The tmux path named in Settings, if any.
    pub(crate) fn named(&self) -> Option<String> {
        let host = self.lock().host.clone()?;
        host.get(locate::PATH_KEY).filter(|named| !named.trim().is_empty())
    }

    /// Forgets where tmux was found and reads every open tab again.
    pub(crate) fn look_again(&self) {
        let tabs: Vec<Arc<Core>> = {
            let mut book = self.lock();
            book.places.clear();
            book.tabs.iter().filter_map(Weak::upgrade).collect()
        };
        for core in tabs {
            core.refresh();
        }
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
        let watched = host_id.clone();
        host.spawn(Box::pin(async move { shared.watch(watched, watching).await }));
        let shared = Arc::clone(self);
        let listening = Arc::clone(&host);
        host.spawn(Box::pin(async move { shared.listen(host_id, listening).await }));
    }

    /// Reads the host as soon as tmux says it changed (`listen`), for as
    /// long as the watch runs: a tab's mark and the panel follow a switch
    /// made in tmux at once. The panel shown reads its list again too.
    async fn listen(self: Arc<Self>, host_id: String, host: Arc<dyn Host>) {
        let mut pause = LISTEN_RETRY;
        loop {
            if !self.lock().watching.contains(&host_id) {
                return;
            }
            let live = self.live(&host_id);
            let Some(lease) = live.iter().find_map(|core| core.lease()) else {
                host.sleep(SHOWN).await;
                continue;
            };
            drop(live);
            let started = Instant::now();
            let output = lease.execute_waiting(listen::command(), listen::LONGEST).await;
            match listen::heard(&output) {
                Heard::Changed => {
                    pause = LISTEN_RETRY;
                    let live = self.live(&host_id);
                    let showing: Vec<_> =
                        live.iter().filter(|core| core.showing()).cloned().collect();
                    self.read(&host_id, &host, live).await;
                    for core in showing {
                        core.refresh();
                    }
                }
                Heard::Quiet => pause = LISTEN_RETRY,
                Heard::Failed => {
                    host.sleep(pause).await;
                    pause = (pause * 2).min(LISTEN_RETRY_CAP);
                }
            }
            if started.elapsed() < LISTEN_GAP {
                host.sleep(LISTEN_GAP).await;
            }
        }
    }

    /// Reads the host's panes now, once at a time: a terminal was asked for
    /// that is not among those last read, up to [`HIDDEN`] ago. Whoever
    /// asked asks again.
    pub(crate) fn look_for_panes(self: &Arc<Self>, core: &Core) {
        let host_id = core.host_id.clone();
        if !self.lock().looking.insert(host_id.clone()) {
            return;
        }
        let shared = Arc::clone(self);
        let host = Arc::clone(&core.host);
        core.host.spawn(Box::pin(async move {
            let live = shared.live(&host_id);
            shared.read(&host_id, &host, live).await;
            shared.lock().looking.remove(&host_id);
        }));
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
            match self.read(&host_id, &host, live).await {
                None => continue,
                Some(true) => retry = SHOWN,
                Some(false) => retry = (retry * 2).min(RETRY_CAP),
            }
            waited = Duration::ZERO;
        }
    }

    /// Reads the host's clients and panes once and tells every live tab.
    /// `None` when no tab was free to ask; otherwise whether tmux answered.
    async fn read(
        &self,
        host_id: &str,
        host: &Arc<dyn Host>,
        live: Vec<Arc<Core>>,
    ) -> Option<bool> {
        let lease = live.iter().find(|core| !core.busy()).and_then(|core| core.lease())?;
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
            if self.lock().panes.remove(host_id).is_some() {
                host.refresh();
            }
            return Some(false);
        };
        let (listed, panes) = clients::watch(&listed);
        let changed = {
            let mut book = self.lock();
            if book.panes.get(host_id) == Some(&panes) {
                false
            } else {
                book.panes.insert(host_id.to_owned(), panes);
                true
            }
        };
        let now = Instant::now();
        for (core, epoch) in epochs {
            core.note_clients(&listed, epoch, now);
        }
        if changed {
            host.refresh();
        }
        Some(true)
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

    /// A session made since the last read, up to half a minute ago: asked for,
    /// it is read at once, by one read however many ask.
    #[test]
    fn an_unknown_terminal_is_looked_for_and_then_claimed() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        lease.respond(clients::WATCH, "p|/dev/pts/7|$2|@4|%9\n");
        let (plugin, tab) = opened("lab", &host, Some(lease), Blank::at_prompt());
        tab.core.finish(Ok(()));
        let before = host.spawned.load(Ordering::SeqCst);
        assert!(!tab.core.claim_terminal("pts/7"));
        assert!(!tab.core.claim_terminal("pts/7"));
        assert_eq!(host.spawned.load(Ordering::SeqCst), before + 1);

        let asked: Arc<dyn Host> = host.clone();
        let read = plugin.shared.read("lab", &asked, plugin.shared.live("lab"));
        assert_eq!(cordis_plugin::testing::block_on(read), Some(true));
        assert!(tab.core.claim_terminal("pts/7"));
    }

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
        // The watch, its listener, and the list read a connected tab starts.
        assert_eq!(host.spawned.load(Ordering::SeqCst), 3);
        plugin.shared.lock().panes.insert("lab".into(), Vec::new());
        // Disabling stops the watch task without running it to its end.
        first.core.close();
        plugin.deactivate();
        assert!(plugin.shared.lock().panes.is_empty());
        let _second = open();
        // Watched and listened to again, and read again.
        assert_eq!(host.spawned.load(Ordering::SeqCst), 6);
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
