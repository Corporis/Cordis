//! A second window on a session.
//!
//! The session keeps its shell. A share is the screen as it was when the
//! window joined, then every byte the shell sent after that, and the same
//! two things a window does in return: type, and say how big it is. The
//! window last fitted or typed in is the size the program draws for, as
//! with tmux's `window-size latest`; a share that goes with the size gives
//! it back to the session's own window.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use tether_terminal::ScreenSize;

use super::shared::{Command, Fit, OWN, Shared};
use super::{Ending, SessionError};

pub struct Share {
    state: Vec<u8>,
    size: ScreenSize,
    output: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    shared: Arc<Shared>,
    commands: tokio::sync::mpsc::UnboundedSender<Command>,
    /// This window, as [`Shared::sized_for`] names it.
    id: u64,
    /// What this window last asked for.
    wanted: Mutex<Option<Fit>>,
}

impl Share {
    pub(super) fn new(
        shared: Arc<Shared>,
        commands: tokio::sync::mpsc::UnboundedSender<Command>,
    ) -> Self {
        let (sender, output) = tokio::sync::mpsc::unbounded_channel();
        let (state, size) = {
            // Under the lock the pump feeds under: no byte is both in the
            // state and sent after it, and none is in neither.
            let terminal = shared.lock();
            if !shared.released() {
                shared.shares.lock().expect("shares lock poisoned").push(sender);
            }
            (terminal.state(), terminal.size())
        };
        let id = shared.next_share.fetch_add(1, Ordering::Relaxed);
        Self { state, size, output, shared, commands, id, wanted: Mutex::new(None) }
    }

    /// The screen when this share began, as bytes a fresh terminal of
    /// [`Self::size`] replays: scrollback, modes and cursor included.
    pub fn state(&self) -> &[u8] {
        &self.state
    }

    /// The size the screen was when this share began.
    pub fn size(&self) -> ScreenSize {
        self.size
    }

    /// The next bytes the shell sent, or `None` once the session has
    /// ended and everything before that was delivered.
    ///
    /// Cancel-safe: bytes not yet taken stay queued.
    pub async fn next_output(&mut self) -> Option<Vec<u8>> {
        self.output.recv().await
    }

    /// Sends bytes to the shell, as the session's own window would: this
    /// window takes the size back first, if another has it.
    pub fn write(&self, bytes: Vec<u8>) -> Result<(), SessionError> {
        self.live()?;
        let wanted = *self.wanted.lock().expect("fit lock poisoned");
        super::claim(&self.shared, &self.commands, self.id, wanted)?;
        self.commands.send(Command::Write(bytes)).map_err(|_| SessionError::Ended)
    }

    /// Makes this window's size the one the program draws for.
    pub fn fit(&self, size: ScreenSize, cell: Option<[u32; 2]>) -> Result<(), SessionError> {
        self.live()?;
        *self.wanted.lock().expect("fit lock poisoned") = Some((size, cell));
        super::fit(&self.shared, &self.commands, self.id, size, cell)
    }

    /// The session is still there to type into: it has not ended, and the
    /// window that holds it has not let it go.
    fn live(&self) -> Result<(), SessionError> {
        if self.shared.released() { Err(SessionError::Ended) } else { Ok(()) }
    }

    /// Why the session stopped, once it has.
    pub fn ending(&self) -> Option<Ending> {
        self.shared.ending.lock().expect("ending lock poisoned").clone()
    }
}

/// A window that goes with the size gives it back to the session's own.
impl Drop for Share {
    fn drop(&mut self) {
        if self.live().is_err() || self.shared.sized_for.load(Ordering::Acquire) != self.id {
            return;
        }
        let own = *self.shared.own_fit.lock().expect("fit lock poisoned");
        if let Some((size, cell)) = own {
            let _ = super::fit(&self.shared, &self.commands, OWN, size, cell);
        }
    }
}

impl std::fmt::Debug for Share {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Share").field("size", &self.size).finish_non_exhaustive()
    }
}
