//! A second window on a session.
//!
//! The session keeps its shell. A share is the screen as it was when the
//! window joined, then every byte the shell sent after that, and the same
//! two things a window does in return: type, and say how big it is. Who
//! typed is not recorded, and the window last fitted is the size the
//! program draws for, as with tmux's `window-size latest`.

use std::sync::Arc;

use tether_terminal::ScreenSize;

use super::shared::{Command, Shared};
use super::{Ending, SessionError};

pub struct Share {
    state: Vec<u8>,
    size: ScreenSize,
    output: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    shared: Arc<Shared>,
    commands: tokio::sync::mpsc::UnboundedSender<Command>,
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
        Self { state, size, output, shared, commands }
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

    /// Sends bytes to the shell, as the session's own window would.
    pub fn write(&self, bytes: Vec<u8>) -> Result<(), SessionError> {
        self.live()?;
        self.commands.send(Command::Write(bytes)).map_err(|_| SessionError::Ended)
    }

    /// Makes this window's size the one the program draws for.
    pub fn fit(&self, size: ScreenSize, cell: Option<[u32; 2]>) -> Result<(), SessionError> {
        self.live()?;
        super::fit(&self.shared, &self.commands, size, cell)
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

impl std::fmt::Debug for Share {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Share").field("size", &self.size).finish_non_exhaustive()
    }
}
