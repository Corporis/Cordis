//! Copies in flight between this machine and the far side, removals on it,
//! and the ones that failed (`Transfers`). A finished or stopped copy leaves the list:
//! it is in the directory now, or open in Quick Look, and a row saying so
//! would be decoration.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::time::Instant;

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

// Each Inner owns one file session. Reserve whole selections before the first
// await, including directories which have no transfer row of their own.
type Destination = (String, PathBuf);

pub(crate) struct Download<'a> {
    transfers: &'a Transfers,
    key: Destination,
    pub id: u64,
}

impl Drop for Download<'_> {
    fn drop(&mut self) {
        lock(&self.transfers.downloads).remove(&self.key);
        let mut notice = lock(&self.transfers.repeated);
        if notice.as_ref().is_some_and(|(id, _, _)| *id == self.id) {
            *notice = None;
        }
    }
}

struct Item {
    sampled_at: Instant,
    sampled_bytes: u64,
    bytes_per_second: u64,
    download: Option<u64>,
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
    /// Recent throughput for a running copy. Removals count entries.
    pub bytes_per_second: Option<u64>,
    pub highlighted: bool,
    pub id: u64,
    pub name: String,
    pub direction: Direction,
    /// From 0 to 1.
    pub fraction: f32,
    pub failure: Option<String>,
}

#[derive(Default)]
pub struct Transfers {
    downloads: Mutex<HashMap<Destination, u64>>,
    repeated: Mutex<Option<(u64, String, Instant)>>,
    items: Mutex<Vec<Item>>,
    next: AtomicU64,
    ticking: AtomicBool,
}

impl Transfers {
    pub(crate) fn reserve<'a>(
        &'a self,
        entries: Vec<FileEntry>,
        folder: &str,
    ) -> (Vec<(FileEntry, Download<'a>)>, bool) {
        use std::collections::hash_map::Entry;
        let mut downloads = lock(&self.downloads);
        let mut pending = Vec::new();
        let mut repeated = false;
        for entry in entries {
            let key = (entry.path.clone(), PathBuf::from(folder));
            match downloads.entry(key.clone()) {
                Entry::Occupied(existing) => {
                    *lock(&self.repeated) =
                        Some((*existing.get(), text::display(&entry.name), Instant::now()));
                    repeated = true;
                }
                Entry::Vacant(slot) => {
                    let id = self.next.fetch_add(1, Ordering::Relaxed);
                    slot.insert(id);
                    pending.push((entry, Download { transfers: self, key, id }));
                }
            }
        }
        (pending, repeated)
    }

    pub fn repeated_download(&self) -> Option<(u64, String)> {
        let mut notice = lock(&self.repeated);
        if notice.as_ref().is_some_and(|(_, _, at)| at.elapsed() >= Duration::from_secs(2)) {
            *notice = None;
        }
        notice.as_ref().map(|(id, name, _)| (*id, name.clone()))
    }

    fn start(
        &self,
        download: Option<u64>,
        name: String,
        direction: Direction,
        total: u64,
    ) -> (u64, Arc<Transfer>) {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let transfer = Arc::new(Transfer::new());
        // Said to the host too, which reports the copy while the app is away.
        if total > 0 {
            transfer.expect(total);
        }
        let item = Item {
            sampled_at: Instant::now(),
            sampled_bytes: 0,
            bytes_per_second: 0,
            download,
            id,
            name,
            direction,
            total,
            transfer: transfer.clone(),
            failure: None,
        };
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

    fn sample(&self, now: Instant) {
        for item in lock(&self.items).iter_mut() {
            let elapsed = now.saturating_duration_since(item.sampled_at);
            if elapsed < Duration::from_secs(1)
                || item.failure.is_some()
                || item.direction == Direction::Delete
            {
                continue;
            }
            let done = item.transfer.done();
            let bytes = done.saturating_sub(item.sampled_bytes);
            item.bytes_per_second = (bytes as f64 / elapsed.as_secs_f64()).round() as u64;
            item.sampled_at = now;
            item.sampled_bytes = done;
        }
    }

    fn running(&self) -> bool {
        self.repeated_download().is_some()
            || lock(&self.items).iter().any(|item| item.failure.is_none())
    }

    pub fn rows(&self) -> Vec<TransferRow> {
        let highlight = self.repeated_download().map(|(id, _)| id);
        lock(&self.items)
            .iter()
            .map(|item| TransferRow {
                bytes_per_second: (item.failure.is_none() && item.direction != Direction::Delete)
                    .then_some(item.bytes_per_second),
                highlighted: item.failure.is_none()
                    && highlight.is_some()
                    && item.download == highlight,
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
        download: Option<u64>,
        work: impl FnOnce(Arc<Transfer>) -> BoxFuture<Result<T, TransferError>>,
    ) -> Result<T, TransferError> {
        let (id, transfer) = self.transfers.start(download, text::display(name), direction, total);
        self.tick();
        let result = work(transfer).await;
        self.transfers.settle(id, result.as_ref().err());
        self.host.refresh();
        result
    }

    /// Draws the list again while anything is moving.
    pub(crate) fn tick(self: &Arc<Self>) {
        if self.transfers.ticking.swap(true, Ordering::SeqCst) {
            return;
        }
        self.host.refresh();
        self.spawn(|this| {
            Box::pin(async move {
                while this.transfers.running() {
                    this.host.sleep(TICK).await;
                    this.transfers.sample(Instant::now());
                    this.host.refresh();
                }
                this.transfers.ticking.store(false, Ordering::SeqCst);
                this.host.refresh();
                if this.transfers.running() {
                    this.tick();
                }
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

    #[test]
    fn throughput_uses_recent_bytes_and_actual_elapsed_time() {
        let transfers = Transfers::default();
        let (id, copy) = transfers.start(None, "file".into(), Direction::Down, 5000);
        let start = lock(&transfers.items)[0].sampled_at;
        copy.advance(1500);
        transfers.sample(start + Duration::from_millis(1500));
        assert_eq!(transfers.rows()[0].bytes_per_second, Some(1000));
        copy.advance(1800);
        transfers.sample(start + Duration::from_millis(2500));
        assert_eq!(transfers.rows()[0].bytes_per_second, Some(300));
        transfers.sample(start + Duration::from_millis(3500));
        assert_eq!(transfers.rows()[0].bytes_per_second, Some(0));
        transfers.settle(id, Some(&TransferError::Failed("offline".into())));
        assert_eq!(transfers.rows()[0].bytes_per_second, None);
    }

    /// A removal's row is as far through as the host counted it, not by the
    /// bytes the plugin guessed.
    #[test]
    fn a_removal_is_as_far_through_as_the_host_counted() {
        let transfers = Transfers::default();
        let (_, transfer) = transfers.start(None, "tree".into(), Direction::Delete, 0);
        assert_eq!(transfers.rows()[0].fraction, 0.0);
        transfer.expect(4);
        transfer.advance(1);
        let row = &transfers.rows()[0];
        assert_eq!(row.bytes_per_second, None);
        assert_eq!((row.direction, row.fraction), (Direction::Delete, 0.25));
    }
}
