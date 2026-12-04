//! One host's ports, shared by every terminal on that host (`PortTable`).

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tether_plugin::{Host, Lease};

use crate::scan;

/// Settings ▸ Extensions ▸ Ports: forward a port as it appears.
pub const AUTOMATIC: &str = "automatic";
/// Ports left alone, separated by commas.
pub const IGNORE: &str = "ignore";

const SCAN_FAILED: &str = "the scan failed";
const NOT_FORWARDED: &str = "the port was not forwarded";
/// How often a poll waiting out its interval checks whether to scan sooner.
const TICK: Duration = Duration::from_millis(500);

/// One row. `port` is the far side's; `local_port` is where this device
/// listens, once forwarded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortRow {
    pub port: u16,
    pub name: String,
    pub local_port: Option<u16>,
    pub already_local: bool,
    pub forwarded: bool,
    pub error: Option<String>,
    misses: u8,
}

impl PortRow {
    fn new(port: u16, name: String) -> Self {
        Self { port, name, ..Self::default() }
    }

    pub fn label(&self) -> String {
        match self.local_port {
            Some(local) if local != self.port => format!("{} → {local}", self.port),
            _ => self.port.to_string(),
        }
    }
}

/// A scan is a command on the far side, so it runs no more often than what
/// it finds changes: soon after a change, then less and less often. Forwarding
/// automatically keeps it quick, since a server is about to start.
pub struct Cadence;

impl Cadence {
    pub const QUICKEST: Duration = Duration::from_secs(3);
    pub const SLOWEST: Duration = Duration::from_secs(30);

    pub fn next(after: Duration, changed: bool, forwarding: bool) -> Duration {
        if changed || forwarding { Self::QUICKEST } else { (after * 2).min(Self::SLOWEST) }
    }
}

/// What the panel draws.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub rows: Vec<PortRow>,
    pub scanning: bool,
    pub problem: Option<String>,
}

#[derive(Default)]
struct State {
    rows: Vec<PortRow>,
    scanning: bool,
    problem: Option<String>,
    lease: Option<Arc<dyn Lease>>,
    dismissed: BTreeSet<u16>,
    closed: bool,
    /// The poll loop is running.
    polling: bool,
    /// How many panels of this table are on screen.
    viewers: usize,
    interval: Duration,
    /// A panel came on screen: scan now rather than at the end of the wait.
    nudged: bool,
    /// A scan has answered: what it found was there before anyone looked.
    scanned: bool,
    /// Ports that began listening since a panel was last on screen.
    fresh: BTreeSet<u16>,
}

pub struct Table {
    host: Arc<dyn Host>,
    state: Mutex<State>,
}

impl Table {
    pub fn new(host: Arc<dyn Host>, lease: Option<Arc<dyn Lease>>) -> Self {
        let state = State { lease, interval: Cadence::QUICKEST, ..State::default() };
        Self { host, state: Mutex::new(state) }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn shown(&self) -> Shown {
        let state = self.state();
        Shown { rows: state.rows.clone(), scanning: state.scanning, problem: state.problem.clone() }
    }

    fn automatic(&self) -> bool {
        self.host.get(AUTOMATIC).is_none_or(|value| value != "false")
    }

    /// Polls until closed, or until nobody looks and nothing forwards on its own.
    pub fn start_polling(self: &Arc<Self>) {
        {
            let mut state = self.state();
            if state.polling || state.closed {
                return;
            }
            state.polling = true;
        }
        let table = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            while let Some(pause) = table.poll_once().await {
                let mut waited = Duration::ZERO;
                while waited < pause {
                    table.host.sleep(TICK).await;
                    waited += TICK;
                    let mut state = table.state();
                    if state.closed || std::mem::take(&mut state.nudged) {
                        break;
                    }
                }
            }
        }));
    }

    /// One turn of the poll: the wait before the next, or `None` to stop.
    pub async fn poll_once(&self) -> Option<Duration> {
        let automatic = self.automatic();
        {
            let mut state = self.state();
            if state.closed || (state.viewers == 0 && !automatic) {
                state.polling = false;
                return None;
            }
        }
        let changed = self.scan_once().await;
        let mut state = self.state();
        state.interval = Cadence::next(state.interval, changed, automatic);
        Some(state.interval)
    }

    /// A panel came on screen: scan now, and quickly again after.
    pub fn viewer_came(self: &Arc<Self>) {
        let restart = {
            let mut state = self.state();
            state.viewers += 1;
            state.fresh.clear();
            state.interval = Cadence::QUICKEST;
            state.nudged = true;
            !state.polling
        };
        if restart {
            self.start_polling();
        }
    }

    /// Whether a port began listening that no panel has shown yet.
    pub fn has_fresh(&self) -> bool {
        !self.state().fresh.is_empty()
    }

    pub fn viewer_left(&self) {
        let mut state = self.state();
        state.viewers = state.viewers.saturating_sub(1);
    }

    /// A redial is a new lease. The same id keeps the lease that owns the
    /// listeners; replacing it would drop them.
    pub async fn adopt(&self, next: Option<Arc<dyn Lease>>) {
        {
            let mut state = self.state();
            let same = match (&state.lease, &next) {
                (Some(old), Some(new)) => old.id() == new.id(),
                (None, None) => true,
                _ => false,
            };
            if same {
                return;
            }
            Self::stop_forwarded(&state);
            state.rows.clear();
            state.dismissed.clear();
            state.lease = next;
        }
        self.host.refresh();
        self.scan_once().await;
    }

    /// Whether the list changed. A failed scan changes nothing.
    pub async fn scan_once(&self) -> bool {
        let lease = {
            let mut state = self.state();
            if state.closed || state.scanning {
                return false;
            }
            state.scanning = true;
            state.lease.clone()
        };
        self.host.refresh();
        let scanned = match lease {
            Some(lease) => scan_with(&*lease).await,
            None => Err(SCAN_FAILED.to_owned()),
        };
        let heard = scanned.and_then(|text| scan::parse(&text).ok_or_else(|| SCAN_FAILED.into()));
        let automatic = self.automatic();
        let ignore = scan::ignored(&self.host.get(IGNORE).unwrap_or_default());
        let (changed, waiting) = {
            let mut state = self.state();
            state.scanning = false;
            let heard = match heard {
                Ok(heard) => heard,
                Err(problem) => {
                    state.problem = Some(problem);
                    drop(state);
                    self.host.refresh();
                    return false;
                }
            };
            state.problem = None;
            if state.closed {
                return false;
            }
            let changed = Self::merge(&mut state, heard, &ignore);
            let waiting: Vec<u16> =
                state.rows.iter().filter(|row| !row.forwarded).map(|row| row.port).collect();
            (changed, waiting)
        };
        self.host.refresh();
        // The ports are shown before any forward is asked for: a forward
        // that waits would otherwise leave the list empty for the whole scan.
        if automatic {
            for port in waiting {
                if self.state().closed {
                    break;
                }
                self.forward(port).await;
            }
        }
        changed
    }

    /// The scan's ports over the rows: new ones added, gone ones kept for
    /// one more miss, then dropped and their forward stopped.
    fn merge(state: &mut State, heard: Vec<scan::Heard>, ignore: &BTreeSet<u16>) -> bool {
        let mut next = Vec::new();
        let mut seen = BTreeSet::new();
        for item in heard {
            if ignore.contains(&item.port) || state.dismissed.contains(&item.port) {
                continue;
            }
            seen.insert(item.port);
            let mut row = state
                .rows
                .iter()
                .find(|row| row.port == item.port)
                .cloned()
                .unwrap_or_else(|| PortRow::new(item.port, item.name.clone()));
            row.name = item.name;
            row.misses = 0;
            next.push(row);
        }
        for row in &state.rows {
            if seen.contains(&row.port) {
                continue;
            }
            let mut row = row.clone();
            row.misses += 1;
            if row.misses >= 2 {
                if row.forwarded
                    && let Some(lease) = &state.lease
                {
                    lease.stop(row.port);
                }
            } else {
                next.push(row);
            }
        }
        next.sort_by_key(|row| row.port);
        let unseen = state.scanned && state.viewers == 0;
        let added: Vec<u16> = next
            .iter()
            .map(|row| row.port)
            .filter(|port| !state.rows.iter().any(|row| row.port == *port))
            .collect();
        state.fresh.retain(|port| next.iter().any(|row| row.port == *port));
        if unseen {
            state.fresh.extend(added);
        }
        state.scanned = true;
        let changed = next != state.rows;
        if changed {
            state.rows = next;
        }
        changed
    }

    pub async fn forward(&self, port: u16) {
        let lease = {
            let state = self.state();
            if !state.rows.iter().any(|row| row.port == port) {
                return;
            }
            state.lease.clone()
        };
        let result = match lease {
            Some(lease) => lease.forward(port).await,
            None => Err(NOT_FORWARDED.to_owned()),
        };
        {
            let mut state = self.state();
            if state.closed {
                if result.is_ok()
                    && let Some(lease) = &state.lease
                {
                    lease.stop(port);
                }
                return;
            }
            let Some(row) = state.rows.iter_mut().find(|row| row.port == port) else { return };
            match result {
                Ok(forwarded) => {
                    row.local_port = Some(forwarded.local_port);
                    row.already_local = forwarded.already_local;
                    row.forwarded = true;
                    row.error = None;
                }
                Err(error) => {
                    row.error = Some(if error.is_empty() { NOT_FORWARDED.into() } else { error });
                }
            }
        }
        self.host.refresh();
    }

    /// Shows `error` on the row for `port`, as a failed forward is shown.
    pub fn report(&self, port: u16, error: String) {
        {
            let mut state = self.state();
            let Some(row) = state.rows.iter_mut().find(|row| row.port == port) else { return };
            row.error = Some(error);
        }
        self.host.refresh();
    }

    /// Closed by hand: stays closed while it keeps listening.
    pub fn close(&self, port: u16) {
        {
            let mut state = self.state();
            state.dismissed.insert(port);
            let forwarded = state.rows.iter().any(|row| row.port == port && row.forwarded);
            if forwarded && let Some(lease) = &state.lease {
                lease.stop(port);
            }
            state.rows.retain(|row| row.port != port);
        }
        self.host.refresh();
    }

    pub fn shutdown(&self) {
        let mut state = self.state();
        state.closed = true;
        Self::stop_forwarded(&state);
        state.rows.clear();
    }

    fn stop_forwarded(state: &State) {
        if let Some(lease) = &state.lease {
            for row in state.rows.iter().filter(|row| row.forwarded) {
                lease.stop(row.port);
            }
        }
    }
}

/// The scan's text, or why there is none.
async fn scan_with(lease: &dyn Lease) -> Result<String, String> {
    let output = lease.execute(scan::COMMAND.to_owned()).await?;
    if output.status != Some(0) {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if err.is_empty() {
            SCAN_FAILED.into()
        } else {
            err.chars().take(180).collect()
        });
    }
    String::from_utf8(output.stdout).map_err(|_| SCAN_FAILED.to_owned())
}
