//! Copies in flight between this machine and the far side, removals on it,
//! and the ones that failed (`Transfers`). A finished or stopped copy leaves the list:
//! it is in the directory now, or open in Quick Look, and a row saying so
//! would be decoration.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cordis_plugin::{BoxFuture, FileEntry, FileKind, Transfer, TransferError, text};

use crate::model::{Ask, Inner, lock};

/// How often a running copy's row is drawn again.
const TICK: Duration = Duration::from_millis(250);

/// What a row is doing, which is how the view tells them apart. Only
/// Upload… and a drop send one up; only Delete… removes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Down,
    Up,
    /// Removing on the far side, counted in things rather than bytes.
    Delete,
}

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
#[derive(Clone, Debug, PartialEq)]
pub struct TransferRow {
    pub id: u64,
    pub name: String,
    pub direction: Direction,
    /// From 0 to 1.
    pub fraction: f32,
    pub failure: Option<String>,
}

#[derive(Default)]
pub struct Transfers {
    items: Mutex<Vec<Item>>,
    next: AtomicU64,
    ticking: AtomicBool,
}

impl Transfers {
    fn start(&self, name: String, direction: Direction, total: u64) -> (u64, Arc<Transfer>) {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let transfer = Arc::new(Transfer::new());
        // Said to the host too, which reports the copy while the app is away.
        if total > 0 {
            transfer.expect(total);
        }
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
    pub fn stop(&self, id: u64) {
        let mut items = lock(&self.items);
        if let Some(item) = items.iter().find(|item| item.id == id) {
            item.transfer.stop();
        }
        items.retain(|item| item.id != id || item.failure.is_none());
    }

    pub fn stop_all(&self) {
        lock(&self.items).iter().for_each(|item| item.transfer.stop());
    }

    fn running(&self) -> bool {
        lock(&self.items).iter().any(|item| item.failure.is_none())
    }

    pub fn rows(&self) -> Vec<TransferRow> {
        lock(&self.items)
            .iter()
            .map(|item| TransferRow {
                id: item.id,
                name: item.name.clone(),
                direction: item.direction,
                fraction: match item.transfer.total().unwrap_or(item.total) {
                    0 => 0.0,
                    total => (item.transfer.done() as f64 / total as f64).min(1.0) as f32,
                },
                failure: item.failure.clone(),
            })
            .collect()
    }
}

impl Inner {
    /// Runs one copy with a row of its own, drawn again while it moves.
    pub async fn transfer<T>(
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
    pub async fn download(self: &Arc<Self>, entries: Vec<FileEntry>) {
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

    pub fn ask(&self, ask: Ask) {
        lock(&self.state).ask = Some(ask);
        self.host.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A removal's row is as far through as the host counted it, not by the
    /// bytes the plugin guessed.
    #[test]
    fn a_removal_is_as_far_through_as_the_host_counted() {
        let transfers = Transfers::default();
        let (_, transfer) = transfers.start("tree".into(), Direction::Delete, 0);
        assert_eq!(transfers.rows()[0].fraction, 0.0);
        transfer.expect(4);
        transfer.advance(1);
        let row = &transfers.rows()[0];
        assert_eq!((row.direction, row.fraction), (Direction::Delete, 0.25));
    }
}
