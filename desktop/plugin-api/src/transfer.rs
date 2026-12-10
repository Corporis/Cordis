//! A copy in flight between this machine and the far side, as both ends
//! see it: the host moves the bytes and says how far it got; the plugin
//! shows that and may stop it.

use std::fmt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

type Stop = Box<dyn FnOnce() + Send>;

/// One copy's progress and its Stop. Shared by the plugin and the host.
#[derive(Default)]
pub struct Transfer {
    done: AtomicU64,
    /// What the work is in all: a copy's size, as the plugin knows it, or
    /// how many things a removal takes, which only the host can know. Zero
    /// until either says.
    total: AtomicU64,
    stopped: AtomicBool,
    stop: Mutex<Option<Stop>>,
}

impl Transfer {
    pub fn new() -> Self {
        Self::default()
    }

    /// The host copied `bytes` so far. Never goes back.
    pub fn advance(&self, bytes: u64) {
        self.done.fetch_max(bytes, Ordering::SeqCst);
    }

    /// The bytes copied so far.
    pub fn done(&self) -> u64 {
        self.done.load(Ordering::SeqCst)
    }

    /// The work is `total` long: a copy's size, or the things under what a
    /// removal takes, which the host counts before it starts.
    pub fn expect(&self, total: u64) {
        self.total.store(total, Ordering::SeqCst);
    }

    /// What [`Self::expect`] said, if it has.
    pub fn total(&self) -> Option<u64> {
        Some(self.total.load(Ordering::SeqCst)).filter(|total| *total > 0)
    }

    /// The person's Stop. What [`Self::when_stopped`] left runs now.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let stop = self.stop.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
        if let Some(stop) = stop {
            stop();
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// How the host ends the copy. A Stop that came first is honoured now.
    pub fn when_stopped(&self, stop: impl FnOnce() + Send + 'static) {
        let mut slot = self.stop.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.is_stopped() {
            drop(slot);
            stop();
            return;
        }
        *slot = Some(Box::new(stop));
    }
}

/// Why a copy did not land. A taken name is a question the plugin asks,
/// and a Stop is the person's own: neither is a failure to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferError {
    /// Something is already at the destination, and replacing was not asked.
    Exists,
    /// Stopped before it was whole. Nothing landed.
    Stopped,
    Failed(String),
}

impl fmt::Display for TransferError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exists => formatter.write_str("Something with that name is already there."),
            Self::Stopped => formatter.write_str("Stopped."),
            Self::Failed(reason) => formatter.write_str(reason),
        }
    }
}

impl From<String> for TransferError {
    fn from(reason: String) -> Self {
        Self::Failed(reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn progress_only_goes_forward() {
        let transfer = Transfer::new();
        transfer.advance(10);
        transfer.advance(4);
        assert_eq!(transfer.done(), 10);
    }

    #[test]
    fn a_stop_reaches_the_copy_whether_it_came_before_or_after() {
        let ended = Arc::new(AtomicU64::new(0));
        let late = Transfer::new();
        let counter = Arc::clone(&ended);
        late.when_stopped(move || _ = counter.fetch_add(1, Ordering::SeqCst));
        assert_eq!(ended.load(Ordering::SeqCst), 0);
        late.stop();
        late.stop();
        assert_eq!(ended.load(Ordering::SeqCst), 1);

        let early = Transfer::new();
        early.stop();
        let counter = Arc::clone(&ended);
        early.when_stopped(move || _ = counter.fetch_add(1, Ordering::SeqCst));
        assert!(early.is_stopped());
        assert_eq!(ended.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_failure_reads_as_its_reason() {
        assert_eq!(TransferError::from("No space.".to_owned()).to_string(), "No space.");
        assert_ne!(TransferError::Exists.to_string(), "");
    }
}
