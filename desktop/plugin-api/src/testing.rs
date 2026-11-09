//! A host for a plugin's tests: storage in memory, work run on the spot.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use crate::{BoxFuture, Host};

/// Polls `future` until it is ready. For futures that finish without
/// waiting on anything outside the test — a fake lease's answers.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        std::thread::yield_now();
    }
}

#[derive(Default)]
pub struct FakeHost {
    pub kept: Mutex<HashMap<String, String>>,
    pub opened: Mutex<Vec<String>>,
    pub refreshes: AtomicUsize,
    /// Spawned work is kept, not run: a poll loop would never return.
    pub spawned: AtomicUsize,
}

impl FakeHost {
    pub fn refreshed(&self) -> usize {
        self.refreshes.load(Ordering::SeqCst)
    }
}

impl Host for FakeHost {
    fn spawn(&self, _task: BoxFuture<()>) {
        self.spawned.fetch_add(1, Ordering::SeqCst);
    }

    fn sleep(&self, _duration: Duration) -> BoxFuture<()> {
        Box::pin(async {})
    }

    fn refresh(&self) {
        self.refreshes.fetch_add(1, Ordering::SeqCst);
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        self.opened.lock().unwrap().push(url.to_owned());
        Ok(())
    }

    fn get(&self, key: &str) -> Option<String> {
        self.kept.lock().unwrap().get(key).cloned()
    }

    fn set(&self, key: &str, value: &str) {
        self.kept.lock().unwrap().insert(key.to_owned(), value.to_owned());
    }
}
