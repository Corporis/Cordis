//! What the pump and the consumer both touch, and what the consumer asks of
//! the pump.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};

use tether_terminal::{Modes, Notice, Progress, ScreenSize, Scroll, Terminal};

/// The most notices a session keeps for a consumer that has not taken them.
const KEPT_NOTICES: usize = 8;

use super::Ending;

/// What a consumer asked the session to do.
///
/// A queue rather than direct calls because the producer lives in the pump
/// task: a keystroke arriving while the pump is awaiting output must not wait
/// for output to arrive.
pub(super) enum Command {
    Write(Vec<u8>),
    Resize(ScreenSize, Option<[u32; 2]>),
    /// Stop reading the producer. Bytes stay in the kernel buffer, which is
    /// bounded, instead of being copied into the grid while nobody is looking.
    Pause,
    Resume,
    Close,
}

/// A window's size: the grid, and a cell's pixels where it knows them.
pub(super) type Fit = (ScreenSize, Option<[u32; 2]>);

/// The session's own window, as [`Shared::sized_for`] names it; a share is
/// any other number.
pub(super) const OWN: u64 = 0;

/// How much is parsed before a consumer waiting for the terminal gets a turn.
const FEED_CHUNK: usize = 4096;

/// What feeding some output left to do.
#[derive(Default)]
pub(super) struct Fed {
    pub(super) replies: Vec<u8>,
    /// A program finished a frame and began holding the next.
    pub(super) frame: bool,
    /// A program is part way through a redraw (DECSET 2026).
    pub(super) holding: bool,
}

/// State both the pump and the consumer touch.
pub(super) struct Shared {
    pub(super) terminal: Mutex<Terminal>,
    pub(super) history: Option<crate::history::HistoryArchive>,
    pub(super) history_stopped: AtomicBool,
    pub(super) history_generation: AtomicU64,
    /// Bumped on every observable change, so a consumer can wait rather than
    /// poll. The number itself carries no meaning beyond "different".
    pub(super) generation: AtomicU64,
    pub(super) changed: tokio::sync::watch::Sender<u64>,
    pub(super) ending: Mutex<Option<Ending>>,
    /// Recorded when the producer reports it, which is *before* the stream
    /// ends. Kept apart from `ending` because a session whose shell has
    /// exited is still delivering that shell's last output, and treating the
    /// status as the ending would stop a consumer repainting one frame early.
    pub(super) exit_status: Mutex<Option<u32>>,
    /// The modes as of the last bytes fed, kept apart from the terminal so a
    /// keystroke is encoded without waiting for a parse in progress. A `cat`
    /// flood holds the terminal for a chunk at a time, and the thread that
    /// types is usually the one that draws.
    pub(super) modes: Mutex<Modes>,
    /// A keystroke asked for the live screen while the terminal was busy.
    /// Whoever takes the terminal next moves there first.
    pub(super) scroll_live: AtomicBool,
    /// What a program last asked to copy (`OSC 52`), moved out of the engine
    /// as it is fed. A consumer polls for it on every repaint, hidden tabs
    /// included, and that poll should not queue behind the parser.
    pub(super) clipboard: Mutex<Option<String>>,
    /// The bell and notifications, and the program's progress, moved out
    /// the same way and for the same reason.
    pub(super) notices: Mutex<Vec<Notice>>,
    pub(super) progress: Mutex<Option<Progress>>,
    /// The cursor waits at a password prompt, as of the last feed.
    pub(super) asks_secret: AtomicBool,
    /// Second windows on this session (`Share`), each sent every byte fed
    /// after the state it was given. Taken only under the terminal lock,
    /// which is what keeps a share's state and its bytes in step.
    pub(super) shares: Mutex<Vec<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>>,
    /// The session ended or was dropped: a second window has nothing left
    /// to type into, even while the pump is still being torn down.
    pub(super) released: std::sync::atomic::AtomicBool,
    /// The window the program draws for: [`OWN`], or a share's id. The
    /// window typed in takes the size back, as with tmux's
    /// `window-size latest`.
    pub(super) sized_for: AtomicU64,
    /// What the session's own window last asked for, given back to it
    /// when the share that has the size goes.
    pub(super) own_fit: Mutex<Option<Fit>>,
    /// The next share's id.
    pub(super) next_share: AtomicU64,
}

impl Shared {
    /// The terminal, with any pending return to the live screen applied, so
    /// what the caller reads or changes comes after the keystroke that asked
    /// for it.
    pub(super) fn lock(&self) -> MutexGuard<'_, Terminal> {
        self.settle(self.terminal.lock().expect("terminal lock poisoned"))
    }

    pub(super) fn settle<'a>(
        &self,
        mut terminal: MutexGuard<'a, Terminal>,
    ) -> MutexGuard<'a, Terminal> {
        if self.scroll_live.swap(false, Ordering::AcqRel) {
            terminal.scroll(Scroll::Live);
        }
        terminal
    }

    /// Returns the viewport to the live screen now if the terminal is free,
    /// or leaves it to whoever holds it.
    pub(super) fn request_live(&self) {
        self.scroll_live.store(true, Ordering::Release);
        match self.terminal.try_lock() {
            Ok(terminal) => drop(self.settle(terminal)),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Poisoned(_)) => panic!("terminal lock poisoned"),
        }
    }

    /// What the pump does under the lock after every feed: publish the
    /// modes the next keystroke is encoded against, and move out a copy
    /// request.
    pub(super) fn absorb(&self, terminal: &mut Terminal) {
        *self.modes.lock().expect("modes lock poisoned") = terminal.modes();
        if let Some(text) = terminal.take_clipboard() {
            *self.clipboard.lock().expect("clipboard lock poisoned") = Some(text);
        }
        let notices = terminal.take_notices();
        if !notices.is_empty() {
            let mut kept = self.notices.lock().expect("notices lock poisoned");
            kept.extend(notices);
            // Nobody took them: the newest few are what matters.
            let over = kept.len().saturating_sub(KEPT_NOTICES);
            kept.drain(..over);
        }
        *self.progress.lock().expect("progress lock poisoned") = terminal.progress();
        self.asks_secret.store(terminal.asks_secret(), Ordering::Release);
    }

    /// Commits output already parsed, waiting for the disk but never while
    /// holding the terminal.
    pub(super) fn checkpoint_history(&self) {
        self.capture_history();
        if let Some(history) = &self.history {
            history.settle();
        }
    }

    /// Hands the archive what was parsed since it was last given a screen.
    pub(super) fn capture_history(&self) {
        let generation = self.generation.load(Ordering::Relaxed);
        if generation != self.history_generation.swap(generation, Ordering::Relaxed) {
            self.hand_over_history();
        }
    }

    /// Commits what waits for the disk once there is too much of it, so a
    /// flood is held back rather than held in memory.
    pub(super) fn hold_back(&self) {
        if let Some(history) = self.history.as_ref().filter(|history| history.behind()) {
            self.hand_over_history();
            history.settle();
        }
    }

    fn hand_over_history(&self) {
        let Some(history) = &self.history else { return };
        // Handed over under the lock, so it keeps the order of the resize or
        // close it races with.
        let mut terminal = self.lock();
        if !self.history_stopped.load(Ordering::Relaxed) {
            let events = terminal.take_history_events();
            history.enqueue(events, Some(terminal.history_screen()));
        }
    }

    /// Feeds output in pieces short enough that whoever draws never waits
    /// long for the terminal. The replies the engine owes the far side.
    pub(super) fn feed(&self, bytes: &[u8]) -> Fed {
        let mut fed = Fed::default();
        for chunk in bytes.chunks(FEED_CHUNK) {
            let mut terminal = self.lock();
            terminal.feed(chunk);
            self.copy_to_shares(chunk);
            self.absorb(&mut terminal);
            fed.replies.extend(terminal.take_replies());
            fed.frame |= terminal.take_captured();
            fed.holding = terminal.holding();
            if let Some(history) = &self.history {
                let events = terminal.take_history_events();
                let recorded = !self.history_stopped.load(Ordering::Relaxed);
                if recorded && !events.is_empty() {
                    history.enqueue(events, None);
                }
            }
        }
        fed
    }

    /// Shows what a program is part way through drawing.
    pub(super) fn end_hold(&self) {
        self.lock().end_hold();
        self.announce();
    }

    /// Wakes anyone waiting. Called after every mutation of the terminal, and
    /// once more when the session ends so a waiter is never left parked on a
    /// session that will never speak again.
    pub(super) fn announce(&self) {
        let next = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        // A send failure means no consumer is listening, which is ordinary.
        let _ = self.changed.send(next);
    }

    /// Sends what was just fed to every second window, forgetting any that
    /// went away. Called under the terminal lock.
    fn copy_to_shares(&self, bytes: &[u8]) {
        let mut shares = self.shares.lock().expect("shares lock poisoned");
        if !shares.is_empty() {
            shares.retain(|share| share.send(bytes.to_vec()).is_ok());
        }
    }

    /// Ends every second window's output: the session will feed nothing
    /// more.
    pub(super) fn release_shares(&self) {
        self.released.store(true, std::sync::atomic::Ordering::SeqCst);
        self.shares.lock().expect("shares lock poisoned").clear();
    }

    /// Whether [`Self::release_shares`] has run.
    pub(super) fn released(&self) -> bool {
        self.released.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn finish(&self, ending: Ending) {
        self.checkpoint_history();
        {
            let mut slot = self.ending.lock().expect("ending lock poisoned");
            if slot.is_none() {
                *slot = Some(ending);
            }
        }
        self.release_shares();
        self.announce();
    }
}
