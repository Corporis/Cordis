//! Copies in flight between this machine and the far side, and the ones
//! that failed (`Transfers`). A finished or stopped copy leaves the list:
//! it is in the directory now, or open in Quick Look, and a row saying so
//! would be decoration.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tether_plugin::{BoxFuture, FileEntry, FileKind, Transfer, TransferError, text};

use crate::model::{Ask, Inner, lock};

/// How often a running copy's row is drawn again.
const TICK: Duration = Duration::from_millis(250);

// Only the view reads a row, and only Upload… and a drop send one up.
#[cfg_attr(not(any(test, feature = "gpui")), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Down,
    Up,
}

#[cfg_attr(not(any(test, feature = "gpui")), allow(dead_code))]
struct Item {
    id: u64,
    /// Displayable already.
    name: String,
    direction: Direction,
    total: u64,
    transfer: Arc<Transfer>,
    failure: Option<String>,
}

/// One row under the list.
#[cfg(any(test, feature = "gpui"))]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TransferRow {
    pub id: u64,
    pub name: String,
    pub direction: Direction,
    /// From 0 to 1.
    pub fraction: f32,
    pub failure: Option<String>,
}

#[derive(Default)]
pub(crate) struct Transfers {
    items: Mutex<Vec<Item>>,
    next: AtomicU64,
    ticking: AtomicBool,
}

impl Transfers {
    fn start(&self, name: String, direction: Direction, total: u64) -> (u64, Arc<Transfer>) {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let transfer = Arc::new(Transfer::new());
        let item = Item { id, name, direction, total, transfer: transfer.clone(), failure: None };
        lock(&self.items).push(item);
        (id, transfer)
    }

    /// A finished copy leaves; a stopped one too; a taken name is a question,
    /// not a failure. A failure stays, saying why.
    fn settle(&self, id: u64, error: Option<&TransferError>) {
        let mut items = lock(&self.items);
        match error {
            Some(TransferError::Failed(reason)) => {
                if let Some(item) = items.iter_mut().find(|item| item.id == id) {
                    item.failure = Some(reason.clone());
                }
            }
            _ => items.retain(|item| item.id != id),
        }
    }

    /// Stops a running copy, or forgets a failed one.
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn stop(&self, id: u64) {
        let mut items = lock(&self.items);
        if let Some(item) = items.iter().find(|item| item.id == id) {
            item.transfer.stop();
        }
        items.retain(|item| item.id != id || item.failure.is_none());
    }

    pub(crate) fn stop_all(&self) {
        lock(&self.items).iter().for_each(|item| item.transfer.stop());
    }

    fn running(&self) -> bool {
        lock(&self.items).iter().any(|item| item.failure.is_none())
    }

    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn rows(&self) -> Vec<TransferRow> {
        lock(&self.items)
            .iter()
            .map(|item| TransferRow {
                id: item.id,
                name: item.name.clone(),
                direction: item.direction,
                fraction: if item.total == 0 {
                    0.0
                } else {
                    (item.transfer.done() as f64 / item.total as f64).min(1.0) as f32
                },
                failure: item.failure.clone(),
            })
            .collect()
    }
}

impl Inner {
    /// Runs one copy with a row of its own, drawn again while it moves.
    pub(crate) async fn transfer<T>(
        self: &Arc<Self>,
        name: &str,
        direction: Direction,
        total: u64,
        work: impl FnOnce(Arc<Transfer>) -> BoxFuture<Result<T, TransferError>>,
    ) -> Result<T, TransferError> {
        let (id, transfer) = self.transfers.start(text::display(name), direction, total);
        self.tick();
        let result = work(transfer).await;
        self.transfers.settle(id, result.as_ref().err());
        self.host.refresh();
        result
    }

    /// Draws the list again while anything is moving.
    fn tick(self: &Arc<Self>) {
        if self.transfers.ticking.swap(true, Ordering::SeqCst) {
            return;
        }
        self.host.refresh();
        self.spawn(|this| {
            Box::pin(async move {
                while this.transfers.running() {
                    this.host.sleep(TICK).await;
                    this.host.refresh();
                }
                this.transfers.ticking.store(false, Ordering::SeqCst);
            })
        });
    }

    /// Saves `entries` into the folder set in Settings, or asks for one. A
    /// folder goes with what is in it (`save.rs`).
    pub(crate) async fn download(self: &Arc<Self>, entries: Vec<FileEntry>) {
        let entries: Vec<FileEntry> =
            entries.into_iter().filter(|entry| entry.kind != FileKind::Other).collect();
        if entries.is_empty() {
            return;
        }
        match crate::prefs::download_folder(&*self.host) {
            Some(folder) => self.save_into(entries, folder).await,
            None => self.ask(Ask::SaveTo { entries }),
        }
    }

    pub(crate) fn ask(&self, ask: Ask) {
        lock(&self.state).ask = Some(ask);
        self.host.refresh();
    }
}
