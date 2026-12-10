//! The copies and removals running right now, whoever started them — the
//! file browser's rows, or files pasted into a terminal — as the host does
//! their work. One counts from when its work starts until it ends; one
//! that was stopped no longer counts, though it may take a moment to end.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use cordis_plugin::Transfer;

use crate::sync::lock;

/// What a piece of work does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// A copy from the far side to this device, in bytes.
    Down,
    /// A copy from this device to the far side, in bytes.
    Up,
    /// A removal on the far side, in the things it takes.
    Remove,
}

struct Item {
    id: u64,
    direction: Direction,
    transfer: Arc<Transfer>,
}

/// Every copy and removal in flight.
#[derive(Default)]
pub struct InFlight {
    items: Mutex<Vec<Item>>,
    next: AtomicU64,
}

/// A piece of work counted while this is held: dropped as it ends,
/// however it ends.
#[must_use = "the work stops counting when this is dropped"]
pub struct Tracked {
    owner: Weak<InFlight>,
    id: u64,
}

impl Drop for Tracked {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.upgrade() {
            lock(&owner.items).retain(|item| item.id != self.id);
        }
    }
}

/// The work running, together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Moving {
    pub down: usize,
    pub up: usize,
    pub removals: usize,
    /// Bytes copied so far, across the copies.
    pub bytes: u64,
    /// Bytes the copies are in all; one of unknown size counts what it has done.
    pub of_bytes: u64,
    /// How far through, in thousandths of a piece, summed over the pieces:
    /// each counts the same, a byte and a removed thing being unlike.
    pub parts: u64,
}

/// What a piece of work counts as whole.
pub const PART: u64 = 1_000;

impl Moving {
    /// Pieces of work in all.
    pub fn count(&self) -> usize {
        self.down + self.up + self.removals
    }
}

impl InFlight {
    /// Counts `transfer` until the returned guard is dropped.
    pub fn track(self: &Arc<Self>, transfer: &Arc<Transfer>, direction: Direction) -> Tracked {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        lock(&self.items).push(Item { id, direction, transfer: Arc::clone(transfer) });
        Tracked { owner: Arc::downgrade(self), id }
    }

    /// The work still running — none stopped — or `None` when there is none.
    pub fn moving(&self) -> Option<Moving> {
        let items = lock(&self.items);
        let mut moving = Moving::default();
        for item in items.iter().filter(|item| !item.transfer.is_stopped()) {
            let done = item.transfer.done();
            let total = item.transfer.total();
            match item.direction {
                Direction::Down => moving.down += 1,
                Direction::Up => moving.up += 1,
                Direction::Remove => moving.removals += 1,
            }
            if item.direction != Direction::Remove {
                moving.bytes = moving.bytes.saturating_add(done);
                moving.of_bytes = moving.of_bytes.saturating_add(total.unwrap_or(0).max(done));
            }
            moving.parts += total.map_or(0, |total| done.min(total).saturating_mul(PART) / total);
        }
        (moving.count() > 0).then_some(moving)
    }

    /// Stops every piece of work, as each one's own Stop would.
    pub fn stop_all(&self) {
        // Each Stop runs outside the lock: it may end the work, whose guard takes it.
        let transfers: Vec<Arc<Transfer>> =
            lock(&self.items).iter().map(|item| Arc::clone(&item.transfer)).collect();
        transfers.iter().for_each(|transfer| transfer.stop());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sized(total: u64) -> Arc<Transfer> {
        let transfer = Arc::new(Transfer::new());
        transfer.expect(total);
        transfer
    }

    #[test]
    fn work_counts_while_it_is_held_and_not_after() {
        let flight = Arc::new(InFlight::default());
        assert_eq!(flight.moving(), None);
        let down = sized(1_000);
        let up = Arc::new(Transfer::new());
        let held_down = flight.track(&down, Direction::Down);
        let held_up = flight.track(&up, Direction::Up);
        down.advance(250);
        up.advance(40);
        assert_eq!(
            flight.moving(),
            Some(Moving { down: 1, up: 1, removals: 0, bytes: 290, of_bytes: 1_040, parts: 250 })
        );
        drop(held_down);
        let left = flight.moving().unwrap();
        assert_eq!((left.count(), left.bytes, left.parts), (1, 40, 0));
        drop(held_up);
        assert_eq!(flight.moving(), None);
    }

    #[test]
    fn a_removal_counts_its_things_not_bytes() {
        let flight = Arc::new(InFlight::default());
        let removal = sized(4);
        let _held = flight.track(&removal, Direction::Remove);
        removal.advance(1);
        let moving = flight.moving().unwrap();
        assert_eq!((moving.removals, moving.bytes, moving.parts), (1, 0, 250));
    }

    #[test]
    fn stopping_them_all_reaches_each_one_and_they_stop_counting() {
        let flight = Arc::new(InFlight::default());
        let ended = Arc::new(AtomicU64::new(0));
        let transfers: Vec<Arc<Transfer>> = (0..3).map(|_| sized(10)).collect();
        let held: Vec<Tracked> = transfers
            .iter()
            .map(|transfer| {
                let counter = Arc::clone(&ended);
                transfer.when_stopped(move || _ = counter.fetch_add(1, Ordering::SeqCst));
                flight.track(transfer, Direction::Up)
            })
            .collect();
        flight.stop_all();
        assert_eq!(ended.load(Ordering::SeqCst), 3);
        assert_eq!(flight.moving(), None);
        drop(held);
    }

    #[test]
    fn a_guard_outliving_its_list_is_harmless() {
        let flight = Arc::new(InFlight::default());
        let held = flight.track(&Arc::new(Transfer::new()), Direction::Down);
        drop(flight);
        drop(held);
    }
}
