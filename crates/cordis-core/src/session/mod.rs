//! A byte stream bound to a terminal engine.
//!
//! The two halves this crate composes disagree about shape, which is the
//! whole reason a composition layer exists. A [`Producer`] is asynchronous
//! and owns itself; [`Terminal`] is synchronous and wants `&mut`. A consumer
//! — especially one behind an FFI seam — is a third party that asks about the
//! screen whenever it repaints, on a thread we do not control.
//!
//! So the shell goes to a task that owns it outright, the terminal goes
//! behind a lock, and the two talk over a channel. The consumer never sees
//! any of that: it asks for a screen and gets one (spec §16).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cordis_terminal::{
    Found, FoundInView, FrameDelta, Input, Link, Notice, Options, Palette, Position, Progress,
    Screen, ScreenSize, Scroll, Terminal, Viewport,
};

pub use self::share::Share;
use self::shared::{Command, Fit, OWN, Shared};
use crate::connection::Connection;
use crate::frame::{FrameUpdate, ScreenFrame};
use crate::producer::Producer;

mod pump;
mod share;
mod shared;
#[cfg(test)]
mod tests;

/// Why a session stopped.
///
/// Distinguished because a consumer shows different things: a shell that
/// exited normally is a session the person ended, a lost connection is not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ending {
    /// The remote shell exited with this status.
    Exited(u32),
    /// The consumer closed the session.
    Closed,
    /// The stream failed underneath us.
    Lost(String),
}

/// A live terminal session: a shell and the screen it is drawing.
///
/// One type and one input interface, whichever producer it reads from (spec §8).
///
/// Cloneable handles would let two consumers disagree about who owns the
/// lifetime, so this is not `Clone`. Everything on it takes `&self` — a
/// frontend repaints from one thread and types from another, and making that
/// its problem would push our locking into its code.
pub struct TerminalSession {
    id: u64,
    connection: Option<Connection>,
    terminal_name: Option<String>,
    local_process_id: Option<u32>,
    #[cfg(windows)]
    pub(crate) local_program: Option<String>,
    shared: Arc<Shared>,
    commands: tokio::sync::mpsc::UnboundedSender<Command>,
    /// Kept across calls rather than re-subscribed per call: a receiver
    /// created fresh would treat whatever happened before it existed as
    /// already seen, and a change that lands between a repaint and the next
    /// wait would be lost — the screen would then sit stale until the *next*
    /// byte arrived.
    updates: tokio::sync::Mutex<tokio::sync::watch::Receiver<u64>>,
    /// Optional so `close` can take it while `Drop` still has something
    /// to abort. A handle that is `None` has already been awaited.
    pump: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl TerminalSession {
    /// Starts pumping `producer` into a terminal of `size`.
    ///
    /// Takes the producer by value because the session now owns its lifetime;
    /// handing back a stream a caller could also write to would give the far
    /// end two writers and no ordering between them.
    pub fn start<P: Producer>(producer: P, size: ScreenSize, options: Options) -> Self {
        Self::start_recorded(producer, size, options, None)
    }

    pub fn start_recorded<P: Producer>(
        producer: P,
        size: ScreenSize,
        options: Options,
        history: Option<crate::history::HistoryArchive>,
    ) -> Self {
        Self::start_with(producer, size, options, None, None, None, history)
    }

    /// Starts a session that can also run a second command where its shell
    /// is running.
    pub(crate) fn start_with<P: Producer>(
        producer: P,
        size: ScreenSize,
        options: Options,
        connection: Option<Connection>,
        terminal_name: Option<String>,
        local_process_id: Option<u32>,
        history: Option<crate::history::HistoryArchive>,
    ) -> Self {
        let (commands, inbox) = tokio::sync::mpsc::unbounded_channel();
        let (changed, updates) = tokio::sync::watch::channel(0);

        let mut terminal = Terminal::with_options(size, options);
        if let Some(archive) = &history {
            if let Err(error) = archive.begin_session() {
                archive.record_error(error.to_string());
            }
            match archive.tail(options.scrollback_lines) {
                Ok(rows) => {
                    let restored = terminal.restore_history(&rows);
                    if !rows.is_empty() {
                        let mut events = vec![cordis_terminal::HistoryEvent::Truncate(rows.len())];
                        events.extend(restored.into_iter().map(cordis_terminal::HistoryEvent::Row));
                        archive.write(events, terminal.history_screen());
                    }
                }
                Err(error) => archive.record_error(error.to_string()),
            }
            terminal.record_history();
        }
        let modes = terminal.modes();
        let shared = Arc::new(Shared {
            terminal: Mutex::new(terminal),
            history,
            history_stopped: AtomicBool::new(false),
            history_generation: AtomicU64::new(u64::MAX),
            generation: AtomicU64::new(0),
            changed,
            ending: Mutex::new(None),
            exit_status: Mutex::new(None),
            modes: Mutex::new(modes),
            scroll_live: AtomicBool::new(false),
            clipboard: Mutex::new(None),
            notices: Mutex::new(Vec::new()),
            progress: Mutex::new(None),
            asks_secret: AtomicBool::new(false),
            shares: Mutex::new(Vec::new()),
            released: std::sync::atomic::AtomicBool::new(false),
            sized_for: AtomicU64::new(OWN),
            own_fit: Mutex::new(None),
            next_share: AtomicU64::new(OWN + 1),
        });

        let master = match &connection {
            Some(Connection::OpenSsh(client)) => Some(client.clone()),
            _ => None,
        };
        let pump = tokio::spawn(pump::pump(Arc::clone(&shared), producer, inbox, master));

        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            connection,
            terminal_name,
            local_process_id,
            #[cfg(windows)]
            local_program: None,
            shared,
            commands,
            updates: tokio::sync::Mutex::new(updates),
            pump: Mutex::new(Some(pump)),
        }
    }

    /// Which session this is, of all this process started. Unlike a lease's
    /// name, which a redial through the same OpenSSH target has again.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// A lease on whatever can run a second command where this session's
    /// shell is running.
    ///
    /// `None` for a session that has no such thing. Asking is how a consumer
    /// finds out, rather than by knowing which kind of session it holds —
    /// which is the point: a feature built on this works over SSH and on this
    /// machine without being written twice.
    pub fn connection(&self) -> Option<Connection> {
        self.connection.clone()
    }

    /// The terminal name for a local shell, if its PTY exposes one.
    pub fn terminal_name(&self) -> Option<&str> {
        self.terminal_name.as_deref()
    }

    /// The local shell's live working directory when the backend can read it.
    pub fn local_process_id(&self) -> Option<u32> {
        self.local_process_id
    }

    /// The program started in the Windows local terminal.
    #[cfg(windows)]
    pub fn local_program(&self) -> Option<&str> {
        self.local_program.as_deref()
    }

    pub fn current_directory(&self) -> Option<String> {
        self.local_process_id.and_then(cordis_local::current_directory)
    }

    /// Tells the engine what this consumer draws with.
    ///
    /// Only used to answer the far side's colour queries — `OSC 11 ; ?` is
    /// "what is your background?", and a program that hears nothing assumes
    /// a dark one and paints its own theme over every cell. The screen's own
    /// colours are still names, chosen by whoever draws them (spec §12).
    ///
    /// Settable at any time, because appearance is: a person switching their
    /// window to light is the same question asked again.
    pub fn set_palette(&self, palette: Option<Palette>) {
        self.shared.lock().set_palette(palette);
    }

    /// A snapshot of what the screen looks like now.
    pub fn screen(&self) -> Screen {
        self.shared.lock().screen()
    }

    /// Everything needed to draw the screen once, in the shape a frontend
    /// draws (spec §14).
    pub fn frame(&self) -> ScreenFrame {
        let mut terminal = self.shared.lock();
        let mut frame = ScreenFrame::of(&terminal.screen(), terminal.title().to_owned());
        frame.images = terminal.images();
        frame
    }

    /// What changed since the last call. Rows that did not change are absent,
    /// so a small mutation never costs a consumer a whole screen (spec §12).
    pub fn update(&self) -> FrameUpdate {
        let delta: FrameDelta = self.shared.lock().take_frame_delta();
        FrameUpdate::from_delta(&delta)
    }

    /// Text a program asked to copy onto the local clipboard since the last
    /// call. The consumer writes it; this session has no clipboard of its own.
    ///
    /// Does not touch the terminal: the pump moves a copy out as it feeds.
    pub fn take_clipboard(&self) -> Option<String> {
        self.shared.clipboard.lock().expect("clipboard lock poisoned").take()
    }

    /// The bell and the notifications the program asked for since the last
    /// call, oldest first. A consumer polls on every repaint, hidden tabs
    /// included: those are the ones a person is not watching.
    ///
    /// Does not touch the terminal: the pump moves them out as it feeds.
    pub fn take_notices(&self) -> Vec<Notice> {
        std::mem::take(&mut *self.shared.notices.lock().expect("notices lock poisoned"))
    }

    /// The cursor waits at a password, passphrase or PIN prompt, as of the
    /// last feed: a frontend guards the keyboard while it does.
    pub fn asks_secret(&self) -> bool {
        self.shared.asks_secret.load(Ordering::Acquire)
    }

    /// The work the program says it is doing (OSC 9;4), as of the last feed.
    pub fn progress(&self) -> Option<Progress> {
        *self.shared.progress.lock().expect("progress lock poisoned")
    }

    /// Drops scrollback above `keep` lines for the rest of the session.
    pub fn release_history(&self, keep: usize) {
        {
            let mut terminal = self.shared.lock();
            terminal.release_history(keep);
        }
        self.shared.announce();
    }

    /// Stops the pump reading until [`resume`](Self::resume). Close still ends it.
    ///
    /// Output backs up at the producer meanwhile. Over SSH that is the
    /// channel's buffer and then the socket: once they are full the server's
    /// writes stall, its keepalives go unanswered, and it drops the client.
    /// Pause for moments, not for as long as a window is hidden.
    pub fn pause(&self) {
        let _ = self.commands.send(Command::Pause);
    }

    /// Reads the producer again. Output that arrived while paused is delivered then.
    pub fn resume(&self) {
        let _ = self.commands.send(Command::Resume);
    }

    /// Moves the viewport over the scrollback.
    ///
    /// Synchronous, like `resize` and for the same reason: a consumer that
    /// scrolls and then repaints must not be handed the screen it had before
    /// it scrolled.
    pub fn scroll(&self, scroll: Scroll) {
        self.shared.lock().scroll(scroll);
        self.shared.announce();
    }

    /// Shows the previous shell prompt (`older`) or the next at the top of
    /// the screen; `false` when the far side marks none that way (OSC 133).
    pub fn jump_to_prompt(&self, older: bool) -> bool {
        let moved = self.shared.lock().jump_to_prompt(older);
        if moved {
            self.shared.announce();
        }
        moved
    }

    /// The output of the command before the prompt in front, as text.
    pub fn last_output(&self) -> Option<String> {
        self.shared.lock().last_output()
    }

    /// Looks for `needle` on the screen and in the history behind it, and
    /// moves the viewport to the newest match; `None` stops looking.
    pub fn find(&self, needle: Option<&str>) -> Found {
        let found = self.shared.lock().find(needle);
        self.shared.announce();
        found
    }

    /// Moves to the next match toward older output, or toward newer.
    pub fn find_step(&self, older: bool) -> Found {
        let found = self.shared.lock().find_step(older);
        self.shared.announce();
        found
    }

    /// Where the search stands, counting output written since it began.
    pub fn found(&self) -> Found {
        self.shared.lock().found()
    }

    /// The matches on the rows in view, for marking as they are drawn.
    pub fn found_in_view(&self) -> FoundInView {
        self.shared.lock().found_in_view()
    }

    /// Where the viewport is, and how much history is behind it.
    pub fn viewport(&self) -> Viewport {
        self.shared.lock().viewport()
    }

    pub fn size(&self) -> ScreenSize {
        self.shared.lock().size()
    }

    /// What the far side set the window title to.
    pub fn title(&self) -> String {
        self.shared.lock().title().to_owned()
    }

    /// The directory the far side's shell last reported, if it reports one.
    pub fn working_directory(&self) -> Option<String> {
        self.shared.lock().working_directory().map(str::to_owned)
    }

    /// What the text at `position` names — a hyperlink, a web address, or
    /// something shaped like a path — and where it is drawn. Shape only:
    /// whether a path exists is asked of the [`Connection`], not here.
    ///
    /// [`Connection`]: crate::Connection
    pub fn link_at(&self, position: Position) -> Option<Link> {
        self.shared.lock().link_at(position)
    }

    /// `Some` once the session has stopped, and why.
    pub fn ending(&self) -> Option<Ending> {
        self.shared.ending.lock().expect("ending lock poisoned").clone()
    }

    /// The status the remote shell exited with, if it has.
    ///
    /// Available before [`Self::ending`] is, because the far side reports the
    /// status and then keeps writing.
    pub fn exit_status(&self) -> Option<u32> {
        *self.shared.exit_status.lock().expect("exit status lock poisoned")
    }

    /// Waits until something changed, returning `false` once the session has
    /// ended and never will again.
    ///
    /// The shape a repaint loop wants: `while session.changed().await { .. }`
    /// costs nothing while the screen is still and wakes on the first byte.
    pub async fn changed(&self) -> bool {
        if self.ending().is_some() {
            return false;
        }
        let mut updates = self.updates.lock().await;
        // A closed channel means the pump is gone, which is an ending even if
        // it never managed to record one.
        updates.changed().await.is_ok() && self.ending().is_none()
    }

    /// Turns something the person did into bytes and sends them.
    ///
    /// Never waits for the parser. The modes are the ones published after
    /// the last bytes fed — a single point in the stream, so an arrow key is
    /// never encoded against half of a mode change — and the key goes on the
    /// same queue as every other write, so keys keep their order.
    pub fn send(&self, input: &Input) -> Result<(), SessionError> {
        // Typing returns to the live screen, the way every terminal does.
        // A keystroke whose echo lands somewhere off-screen reads as a
        // terminal that ignored it — so this belongs here, above the
        // engine, rather than being left for each frontend to remember.
        self.shared.request_live();
        let modes = *self.shared.modes.lock().expect("modes lock poisoned");
        #[cfg(windows)]
        let bytes = match input {
            Input::Paste(text)
                if matches!(&self.connection, Some(Connection::Local))
                    && !modes.bracketed_paste
                    && text.contains('\n') =>
            {
                conpty_paste(text)
            }
            _ => input.encode(modes),
        };
        #[cfg(not(windows))]
        let bytes = input.encode(modes);
        if bytes.is_empty() {
            // A key with no encoding is not an error — F21 exists on keyboards
            // and on no terminal.
            return Ok(());
        }
        self.write(bytes)
    }

    /// Send wheel events to mouse-aware applications, or scroll local history.
    pub fn wheel(
        &self,
        lines: i32,
        row: u16,
        column: u16,
        local: bool,
    ) -> Result<(), SessionError> {
        let bytes = {
            let mut terminal = self.shared.terminal.lock().expect("terminal lock poisoned");
            let bytes = if local { None } else { terminal.encode_wheel(lines, row, column) };
            if bytes.is_none() {
                terminal.scroll(Scroll::Lines(lines.saturating_neg()));
            }
            bytes
        };
        // A wheel over this side's history moved the viewport, which a
        // repaint loop only hears about from here, as it does from `scroll`.
        if bytes.is_none() {
            self.shared.announce();
        }
        match bytes {
            Some(bytes) if !bytes.is_empty() => self.write(bytes),
            _ => Ok(()),
        }
    }

    /// Sends bytes as they are, for a consumer that has its own encoding.
    ///
    /// Typed here, they take the size back from a second window that has
    /// it: the window in use is the one the program draws for.
    pub fn write(&self, bytes: Vec<u8>) -> Result<(), SessionError> {
        let wanted = *self.shared.own_fit.lock().expect("fit lock poisoned");
        claim(&self.shared, &self.commands, OWN, wanted)?;
        self.commands.send(Command::Write(bytes)).map_err(|_| SessionError::Ended)
    }

    /// Tells both halves the window changed size.
    ///
    /// Both, in that order, and not by the consumer calling two APIs: a
    /// terminal resized without telling the far side leaves full-screen
    /// programs drawing to the old geometry.
    pub fn resize(&self, size: ScreenSize) -> Result<(), SessionError> {
        self.fit(size, None)
    }

    /// [`Self::resize`], with the physical pixel size of a cell where `cell`
    /// says it: what programs scale the images they draw by. One call, so a
    /// font that changes both is one redraw on the far side.
    pub fn fit(&self, size: ScreenSize, cell: Option<[u32; 2]>) -> Result<(), SessionError> {
        *self.shared.own_fit.lock().expect("fit lock poisoned") = Some((size, cell));
        fit(&self.shared, &self.commands, OWN, size, cell)
    }

    /// A second window on this session: the screen as it is now, then every
    /// byte the shell sends after it, and a way to type and resize. The
    /// session still owns the shell; a share ends when it does.
    pub fn share(&self) -> Share {
        Share::new(Arc::clone(&self.shared), self.commands.clone())
    }

    /// Asks the session to end without waiting for it to finish.
    ///
    /// Exists for a consumer that holds the session behind a shared handle
    /// and so cannot consume it — a frontend closing a window, where there is
    /// nothing useful to await and nowhere to report a failure to.
    /// Commit output already parsed before releasing the consumer's handle.
    pub fn checkpoint_history(&self) {
        self.shared.checkpoint_history();
    }

    pub fn history_error(&self) -> Option<String> {
        self.shared.history.as_ref().and_then(|history| history.error())
    }

    pub fn close_in_place(&self) {
        let mut stopped = None;
        {
            let mut terminal = self.shared.lock();
            if !self.shared.history_stopped.swap(true, Ordering::Relaxed)
                && let Some(history) = &self.shared.history
            {
                let events = terminal.take_history_events();
                history.enqueue(events, Some(terminal.history_screen()));
                stopped = Some(history);
            }
        }
        if let Some(history) = stopped {
            history.flush();
        }
        // A closed channel means the pump already stopped, which is the
        // outcome being asked for.
        let _ = self.commands.send(Command::Close);
    }

    /// Ends the session and waits for the pump to stop.
    pub async fn close(self) -> Result<(), SessionError> {
        // A closed channel means the pump already stopped, which is what was
        // being asked for.
        let _ = self.commands.send(Command::Close);

        let pump = self.pump.lock().expect("pump lock poisoned").take();
        match pump {
            Some(pump) => pump.await.map_err(|error| SessionError::Failed(error.to_string())),
            None => Ok(()),
        }
    }
}

/// A Windows console receives Return as CR. Send LF and CRLF as one Return
/// each, preserving lone CR and the original UTF-8 bytes.
#[cfg(windows)]
fn conpty_paste(text: &str) -> Vec<u8> {
    let mut source = text.bytes().peekable();
    let mut bytes = Vec::with_capacity(text.len());
    while let Some(byte) = source.next() {
        match byte {
            b'\r' if source.peek() == Some(&b'\n') => {}
            b'\n' => bytes.push(b'\r'),
            _ => bytes.push(byte),
        }
    }
    bytes
}

/// `window`'s size made the program's again before it types, when another
/// window has it. Only then is the terminal taken: a keystroke in the
/// window that has the size never waits on the parser.
fn claim(
    shared: &Shared,
    commands: &tokio::sync::mpsc::UnboundedSender<Command>,
    window: u64,
    wanted: Option<Fit>,
) -> Result<(), SessionError> {
    match wanted {
        Some((size, cell)) if shared.sized_for.load(Ordering::Acquire) != window => {
            fit(shared, commands, window, size, cell)
        }
        _ => Ok(()),
    }
}

/// Resizes the engine and tells the producer, for `window`, which then has
/// the size.
fn fit(
    shared: &Shared,
    commands: &tokio::sync::mpsc::UnboundedSender<Command>,
    window: u64,
    size: ScreenSize,
    cell: Option<[u32; 2]>,
) -> Result<(), SessionError> {
    // The engine resizes here rather than in the pump. Queueing both
    // halves made `size()` report the old geometry until the pump next
    // ran, so a consumer that resized and then laid out its view laid it
    // out against a screen that no longer existed.
    let (cell, replies) = {
        let mut terminal = shared.lock();
        terminal.fit(size, cell);
        shared.sized_for.store(window, Ordering::Release);
        // A program in mode 2048 is told in band as well.
        (terminal.cell_size(), terminal.take_replies())
    };
    shared.announce();

    // Telling the far side stays asynchronous: it is a write, and a
    // write can block.
    commands.send(Command::Resize(size, cell)).map_err(|_| SessionError::Ended)?;
    if replies.is_empty() {
        return Ok(());
    }
    commands.send(Command::Write(replies)).map_err(|_| SessionError::Ended)
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        // A second window must not wait on a shell nobody holds.
        self.shared.release_shares();
        self.close_in_place();
        // Dropping the handle must not leave a task holding a socket open.
        // The pump also observes the command channel closing, but aborting is
        // what makes it prompt rather than eventual. Already `None` when
        // `close` ran, in which case the task is finished anyway.
        if let Some(pump) = self.pump.lock().expect("pump lock poisoned").take() {
            pump.abort();
        }
    }
}

impl std::fmt::Debug for TerminalSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalSession")
            .field("size", &self.size())
            .field("ending", &self.ending())
            .finish()
    }
}

/// What can go wrong once a session is running.
///
/// Short, because by this point the connection exists: the interesting
/// failures already happened during [`crate::dial`].
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum SessionError {
    #[error("the session has ended")]
    Ended,
    #[error("the session failed: {0}")]
    Failed(String),
}
