//! The engine: bytes in, screen state and damage out.

use std::sync::Arc;

use ghostty_vt::terminal::Event;

use crate::damage::{Changes, RowSpan, ScreenDamage};
use crate::directory;
use crate::find::{Found, FoundInView};
use crate::ghostty::{Ghostty, TerminalImage};
use crate::history::{Capture, Checkpoint, HistoryEvent, HistoryRow};
use crate::input::{Input, Modifiers, PointerButton, PointerPhase};
use crate::link::{self, Link};
use crate::notice::{self, Notice, Notices, Progress};
use crate::palette::Palette;
use crate::screen::{Cell, Cursor, Modes, Screen};
use crate::scroll::{Scroll, Viewport};
use crate::shadow::Shadow;
use crate::size::{Position, ScreenSize};
/// Maximum decoded text from one remote clipboard write.
const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;

/// Keep room for double-width characters during resize.
const MINIMUM_COLUMNS: u16 = 2;

fn usable(size: ScreenSize) -> ScreenSize {
    ScreenSize::new(size.columns.max(MINIMUM_COLUMNS), size.rows.max(1))
}

/// How a terminal is configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// How many lines of scrollback to keep.
    ///
    /// A real cost, not a preference: every line is retained memory, and a
    /// resize reflows all of them. An embedder on a phone and one on a
    /// workstation want different numbers.
    pub scrollback_lines: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self { scrollback_lines: 10_000 }
    }
}

/// What a frontend needs in order to draw the next frame, and nothing else.
///
/// `full` replaces the screen. Otherwise `rows` is only the lines the damage
/// named — empty when the grid did not change and only the cursor or the
/// title did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameDelta {
    /// The whole screen, when the damage was not a list of rows.
    pub full: Option<Screen>,
    pub rows: Vec<(u16, Vec<Cell>)>,
    pub cursor: Cursor,
    pub title: String,
    pub viewport: Viewport,
    pub modes: Modes,
    pub size: ScreenSize,
    pub images: Arc<[TerminalImage]>,
}

/// A headless terminal.
///
/// Feed it the bytes a remote shell produced; ask it what the screen looks
/// like and what changed. It reaches no network and draws nothing.
pub struct Terminal {
    display: Ghostty,
    size: ScreenSize,
    /// Previous values, so a change can be reported as a change rather than
    /// re-sent every frame.
    last_cursor: Option<Cursor>,
    last_modes: Option<Modes>,
    title: String,
    /// The bell and notifications, until taken.
    notices: Notices,
    /// The work the program says it is doing (OSC 9;4).
    progress: Option<Progress>,
    /// The cursor was on a marked prompt after the last feed.
    at_prompt: bool,
    /// When the command now running left its prompt.
    command_began: Option<std::time::Instant>,
    replies: Vec<u8>,
    clipboard: Option<String>,
    palette: Option<Palette>,
    /// Set when a title arrived and no consumer has been told yet.
    title_changed: bool,
    /// History depth at the last `take_changes`, so the next one can say how
    /// many lines went past.
    last_history: usize,
    pending_full_damage: bool,
    /// What the consumer was last given, so what the engine's damage
    /// missed is found by comparing.
    shadow: Shadow,
    /// Where the far side's shell last said it was.
    directory: Option<String>,
    /// Whether anything has reached the engine since the last
    /// [`take_changes`](Terminal::take_changes).
    ///
    /// The engine marks the cursor's old and new cells damaged on every
    /// `damage()` call, so asking it twice in a row reports a change that did
    /// not happen. Nothing can have changed if no bytes arrived and no resize
    /// occurred, so that is what we check, rather than trying to tell a
    /// spurious cursor span from a real one.
    dirty: bool,
    /// How much history this terminal may keep. Lowered for the rest of the
    /// session when memory is short, so a warning cannot grow back.
    scrollback_limit: usize,
    history: Option<Capture>,
}

impl Terminal {
    pub fn new(size: ScreenSize) -> Self {
        Self::with_options(size, Options::default())
    }

    pub fn with_options(size: ScreenSize, options: Options) -> Self {
        let size = usable(size);
        Self {
            display: Ghostty::new(size, options.scrollback_lines)
                .expect("create Ghostty terminal and render state"),
            size,
            last_cursor: None,
            last_modes: None,
            title: String::new(),
            notices: Notices::default(),
            progress: None,
            at_prompt: false,
            command_began: None,
            replies: Vec::new(),
            clipboard: None,
            palette: None,
            title_changed: false,
            last_history: 0,
            pending_full_damage: false,
            shadow: Shadow::default(),
            directory: None,
            // A terminal nobody has drawn yet needs a first full paint.
            dirty: true,
            scrollback_limit: options.scrollback_lines,
            history: None,
        }
    }

    /// Warm a fresh terminal with a bounded tail. This only draws content;
    /// it cannot send input or terminal replies to the new shell.
    pub fn restore_history(&mut self, rows: &[HistoryRow]) -> Vec<HistoryRow> {
        if rows.is_empty() {
            return Vec::new();
        }
        self.display.set_scrollback_limit(None);
        self.display.feed(&crate::history::display_bytes(rows));
        let restored =
            self.display.history_rows(self.size.columns, 0..self.display.history_depth());
        self.display.set_scrollback_limit(Some(self.scrollback_limit));
        self.dirty = true;
        restored
    }

    /// Capture completed main-screen rows independently of frame publication.
    pub fn record_history(&mut self) {
        self.history = Some(crate::history::Capture::default());
    }

    pub fn pending_history_events(&self) -> usize {
        self.history.as_ref().map_or(0, |h| h.events.len())
    }

    pub fn take_history_events(&mut self) -> Vec<crate::HistoryEvent> {
        self.history.as_mut().map(|h| std::mem::take(&mut h.events)).unwrap_or_default()
    }

    /// The main screen, even while a full-screen application is showing.
    pub fn history_screen(&self) -> Vec<HistoryRow> {
        if self.display.is_alternate_screen() {
            self.history.as_ref().map_or_else(Vec::new, |history| history.main_screen.clone())
        } else {
            self.display.active_rows(self.size.columns, 0..usize::from(self.size.rows))
        }
    }

    pub fn size(&self) -> ScreenSize {
        self.size
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// Feeds bytes from the far side.
    ///
    /// Byte-oriented, and safe to call with a stream split anywhere: an escape
    /// sequence or a UTF-8 scalar cut across two calls is resumed, not
    /// dropped. A network delivers whatever sizes it likes, so this is not a
    /// nicety.
    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.dirty = true;
        if self.history.is_some() {
            self.feed_recorded(bytes);
        } else {
            self.display.feed(bytes);
        }
        self.display.cap_viewport(self.scrollback_limit);
        self.collect_events();
        self.follow_command();
    }

    /// A marked prompt left is a command begun; one come back to, after
    /// one began, is that command finished ([`Notice::Finished`]). A full
    /// screen program is no prompt either way.
    fn follow_command(&mut self) {
        if self.display.is_alternate_screen() {
            return;
        }
        let at_prompt = self.display.cursor_at_prompt();
        match (self.at_prompt, at_prompt) {
            (true, false) => self.command_began = Some(std::time::Instant::now()),
            (false, true) => {
                if let Some(began) = self.command_began.take() {
                    self.notices.finished(began.elapsed());
                }
            }
            _ => {}
        }
        self.at_prompt = at_prompt;
    }

    fn feed_recorded(&mut self, mut bytes: &[u8]) {
        let capture = self.history.as_mut().expect("recording enabled");
        // Reserve room for each write. Ghostty's page-granularity pruning would
        // otherwise discard completed rows before the archive can read them.
        let chunk_size = (1_048_576 / usize::from(self.size.columns)).clamp(256, 8192);
        while !bytes.is_empty() {
            let chunk = &bytes[..bytes.len().min(chunk_size)];
            let boundary = capture.boundary.next(chunk);
            let end = boundary.map_or(chunk.len(), |(index, _)| index);
            let alternate = self.display.is_alternate_screen();
            let before = self.display.history_depth();
            if !alternate {
                self.display.set_scrollback_limit(None);
            }
            if end > 0 {
                self.display.feed(&chunk[..end]);
            }
            if !alternate {
                let after = self.display.history_depth();
                capture.events.extend(
                    self.display
                        .history_rows(self.size.columns, before..after)
                        .into_iter()
                        .map(HistoryEvent::Row),
                );
            }
            if let Some((index, checkpoint)) = boundary {
                let depth = self.display.history_depth();
                let primary = (!alternate && checkpoint == Checkpoint::Screen).then(|| {
                    let rows =
                        self.display.active_rows(self.size.columns, 0..usize::from(self.size.rows));
                    (rows, self.display.live_cursor())
                });
                let ended = self.display.finish_sequence(chunk[index]);
                let now_alternate = self.display.is_alternate_screen();
                if ended
                    && (checkpoint == Checkpoint::Reset
                        || (checkpoint == Checkpoint::ClearHistory && !alternate))
                {
                    capture.events.push(HistoryEvent::Clear);
                    capture.main_screen.clear();
                    capture.reflowed = false;
                }
                if !alternate && now_alternate {
                    let (rows, cursor) = primary.unzip();
                    capture.main_screen = rows.unwrap_or_default();
                    capture.main_cursor = cursor.flatten();
                    capture.main_history = depth;
                }
                if alternate && !now_alternate && capture.reflowed {
                    capture.events.push(HistoryEvent::Truncate(capture.main_history));
                    capture.events.extend(
                        self.display
                            .history_rows(self.size.columns, 0..self.display.history_depth())
                            .into_iter()
                            .map(HistoryEvent::Row),
                    );
                    capture.reflowed = false;
                }
                bytes = &bytes[index + 1..];
            } else {
                bytes = &bytes[end..];
            }
            if !self.display.is_alternate_screen() || !capture.reflowed {
                self.display.set_scrollback_limit(Some(self.scrollback_limit));
            }
        }
    }

    fn collect_events(&mut self) {
        for event in self.display.events() {
            match event {
                Event::PtyWrite(bytes) if reply_allowed(self.palette, &bytes) => {
                    self.replies.extend(bytes);
                }
                Event::Bell => self.notices.bell(),
                Event::DesktopNotification { title, body } => self.notices.message(&title, &body),
                Event::ProgressReport { state, progress } => {
                    self.progress = notice::progress(state, progress);
                }
                Event::PwdChanged(raw) => match directory::absolute(&raw) {
                    Some(directory::Reported::At(directory)) => {
                        self.directory = Some(directory);
                    }
                    Some(directory::Reported::Unnamed) => self.directory = None,
                    None => {}
                },
                Event::TitleChanged(title) if title != self.title => {
                    self.title = title;
                    self.title_changed = true;
                }
                Event::ClipboardWrite(write) if write.name.is_empty() => {
                    if let Some(text) = write.contents.into_iter().find_map(|part| {
                        (part.mime.starts_with("text/plain")
                            && !part.data.is_empty()
                            && part.data.len() <= MAX_CLIPBOARD_BYTES)
                            .then(|| String::from_utf8(part.data).ok())
                            .flatten()
                    }) {
                        self.clipboard = Some(text);
                    }
                }
                _ => {}
            }
        }
    }

    /// Whether a program is part way through a redraw it asked not to be
    /// shown (synchronized output, DECSET 2026). Until it finishes, the
    /// screen and its damage are the frame it left. The terminal has no
    /// clock: whoever feeds it ends a hold that never finishes.
    pub fn holding(&self) -> bool {
        self.display.holding()
    }

    /// Shows the screen as it is, finished or not.
    pub fn end_hold(&mut self) {
        self.display.end_hold();
        self.dirty = true;
    }

    /// Whether a program finished a frame and began holding the next since
    /// this was last called: there is a frame to draw although
    /// [`Self::holding`].
    pub fn take_captured(&mut self) -> bool {
        self.display.take_captured()
    }

    /// The directory the far side's shell last reported through `OSC 7`,
    /// ConEmu's `OSC 9 ; 9` on Windows, or iTerm's `OSC 1337 ; CurrentDir`.
    /// `None` until the shell reports a path, and after it reports one whose
    /// name is not UTF-8: unknown, not the directory it left.
    ///
    /// It is the *shell's* directory. A program started from it — an agent,
    /// an editor — may have moved since, and says nothing unless it too
    /// reports; what it prints is still most often relative to this.
    pub fn working_directory(&self) -> Option<&str> {
        self.directory.as_deref()
    }

    /// The hyperlink, URL, or file path at a visible cell. Its spans cover
    /// the visible portions, including when the destination wraps.
    /// The connection's owner can ask whether a detected path exists.
    pub fn link_at(&self, position: Position) -> Option<Link> {
        link::at(&self.display, self.size, self.viewport(), position)
    }

    /// The folders of the paths printed around a visible cell, nearest
    /// first: `build` when `build/build.sh` was printed above it. An agent
    /// names a file in full once and by its name after, so a name the shell's
    /// directory does not have is likely in one of these. Shape only, as
    /// [`Self::link_at`]; a relative folder is relative to the same place
    /// the name is.
    pub fn directories_near(&self, position: Position) -> Vec<String> {
        link::directories_near(&self.display, self.size, self.viewport(), position)
    }

    /// Changes the screen size.
    ///
    /// Always reported as full damage: reflow can move every line.
    pub fn resize(&mut self, size: ScreenSize) {
        self.fit(size, None);
    }

    /// [`Self::resize`], with the physical pixel size of one cell where
    /// `cell` says it: what images are placed by, and what a program that
    /// asks is told. Without it the cell stays what it was.
    pub fn fit(&mut self, size: ScreenSize, cell: Option<[u32; 2]>) {
        let size = usable(size);
        let cell = cell.map(|side| side.map(|pixels| pixels.max(1))).or(self.cell_size());
        if size == self.size {
            if cell != self.cell_size() && self.display.resize(size, cell) {
                self.collect_events();
                self.dirty = true;
            }
            return;
        }
        let before = self.display.history_depth();
        let alternate = self.display.is_alternate_screen();
        if self.history.is_some() {
            self.display.set_scrollback_limit(None);
        }
        if !self.display.resize(size, cell) {
            self.display.set_scrollback_limit(Some(self.scrollback_limit));
            return;
        }
        self.size = size;
        if let Some(history) = &mut self.history {
            if alternate {
                history.reflowed = true;
            } else {
                history.events.push(HistoryEvent::Truncate(before));
                history.events.extend(
                    self.display
                        .history_rows(size.columns, 0..self.display.history_depth())
                        .into_iter()
                        .map(HistoryEvent::Row),
                );
                self.display.set_scrollback_limit(Some(self.scrollback_limit));
            }
        }
        self.display.cap_viewport(self.scrollback_limit);
        self.collect_events();
        self.pending_full_damage = true;
        self.dirty = true;
    }

    /// The cell [`Self::fit`] was last given, or `None` before it was.
    pub fn cell_size(&self) -> Option<[u32; 2]> {
        self.display.cell_size()
    }

    pub fn images(&mut self) -> Arc<[TerminalImage]> {
        self.display.snapshot().images()
    }

    /// Tells the engine what the consumer draws with, so that a program
    /// asking `OSC 4`, `OSC 10`, `OSC 11` or `OSC 12` is answered.
    ///
    /// Nothing about the screen changes: cells still report names. This is
    /// only what to say when asked — and saying nothing is how a light
    /// window ends up with a program painting itself dark over it.
    pub fn set_palette(&mut self, palette: Option<Palette>) {
        self.palette = palette;
        self.display.set_palette(palette);
    }

    /// Takes the replies the terminal owes the far side, if any.
    ///
    /// These must be written back over the same channel the bytes came from.
    /// A program that asked "where is the cursor?" is waiting.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.replies)
    }

    /// Text a program asked to copy onto the local clipboard since the last
    /// call, if it asked.
    ///
    /// `OSC 52`. The consumer writes it to the clipboard of the machine the
    /// person is using. Empty when nothing arrived, and empty again once
    /// taken — a copy is delivered once. A request larger than
    /// [`MAX_CLIPBOARD_BYTES`] is ignored, and a request to read the
    /// clipboard is never answered.
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    /// What changed since this was last called, and clears it.
    pub fn take_changes(&mut self) -> Changes {
        let screen = self.take_screen_damage();

        let cursor = self.display.snapshot().cursor();
        let cursor_changed = self.last_cursor != Some(cursor);
        self.last_cursor = Some(cursor);

        let modes = self.modes();
        let modes_changed = self.last_modes != Some(modes);
        self.last_modes = Some(modes);

        let title = std::mem::take(&mut self.title_changed).then(|| self.title.clone());

        // How much went past since the last time anyone asked. Measured from
        // the history's depth rather than counted during parsing, because the
        // engine is the thing that decides what a scroll is.
        //
        // It saturates: once the history is full, lines keep going past and
        // the depth stops growing, so this reports zero for a terminal that
        // has been running long enough. A consumer using it to hold a
        // scrollback view steady must treat it as a floor, not a total —
        // which is why the viewport is reported as a position as well.
        let history = self.history_lines();
        let scrolled_lines = history.saturating_sub(self.last_history);
        self.last_history = history;

        Changes {
            screen,
            cursor: cursor_changed.then_some(cursor),
            title,
            modes: modes_changed.then_some(modes),
            scrolled_lines,
        }
    }

    /// Turns something the person did into the bytes to send.
    ///
    /// A method rather than a free function because the encoding depends on
    /// modes the *remote* program set: the same arrow key is `ESC [ A` or
    /// `ESC O A` depending on state only the terminal knows.
    pub fn encode(&self, input: &Input) -> Vec<u8> {
        crate::input::encode(input, self.modes())
    }

    /// Wheel notches: positive scrolls down. None means local scrollback.
    pub fn encode_wheel(&self, lines: i32, row: u16, column: u16) -> Option<Vec<u8>> {
        let modes = self.modes();
        if !modes.mouse_reporting {
            return None;
        }
        let event = Input::Pointer {
            button: if lines < 0 { PointerButton::WheelUp } else { PointerButton::WheelDown },
            phase: PointerPhase::Press,
            column: column.min(self.size.columns - 1),
            row: row.min(self.size.rows - 1),
            modifiers: Modifiers::default(),
        };
        Some(crate::input::encode(&event, modes).repeat(lines.unsigned_abs().min(120) as usize))
    }

    /// The screen as bytes: fed to a fresh terminal of the same size, it
    /// shows what this one shows, and the bytes that come next land where
    /// they would have here. What a second window is sent before the live
    /// output. Empty only if the engine could not format its own state.
    ///
    /// The engine formats only the screen in front. Under a full-screen
    /// program that is the alternate screen, so the shell it covers is
    /// drawn first — known only to a terminal that records history, as
    /// every desktop session does.
    pub fn state(&self) -> Vec<u8> {
        let mut bytes = match &self.history {
            Some(capture) if self.display.is_alternate_screen() => {
                covered_screen(&capture.main_screen, capture.main_cursor)
            }
            _ => Vec::new(),
        };
        if let Some(state) = self.display.format_state() {
            bytes.extend_from_slice(&state);
        }
        bytes
    }

    /// The modes the remote program has set, as input would be encoded
    /// against them now.
    pub fn modes(&self) -> Modes {
        self.display.modes()
    }

    /// Where the viewport is, and how much history is behind it.
    pub fn viewport(&self) -> Viewport {
        if self.display.is_alternate_screen() {
            return Viewport::default();
        }
        self.display.viewport(self.scrollback_limit)
    }

    /// How many lines have scrolled off the top and are still kept.
    ///
    /// Zero while the alternate screen is up: a full-screen program's output
    /// is not scrollback, and the engine keeps none for it.
    pub fn history_lines(&self) -> usize {
        self.viewport().history
    }

    /// Moves the viewport over the history.
    ///
    /// Clamped by the engine at both ends, so a caller can send a page up at
    /// the top or a page down at the bottom without checking first — which is
    /// what a scroll wheel does constantly.
    pub fn scroll(&mut self, scroll: Scroll) {
        let viewport = self.viewport();
        let rows = i32::from(self.size.rows);
        let offset = match scroll {
            Scroll::Oldest => viewport.history,
            Scroll::Live => 0,
            scroll => {
                let lines = match scroll {
                    Scroll::Lines(lines) => lines,
                    Scroll::PageUp => rows,
                    Scroll::PageDown => -rows,
                    _ => unreachable!(),
                };
                viewport.offset.saturating_add_signed(lines as isize).min(viewport.history)
            }
        };
        self.display.forget_jump();
        if offset != viewport.offset {
            self.display.set_viewport(offset);
            self.pending_full_damage = true;
            self.dirty = true;
        }
    }

    /// Shows the previous shell prompt (`older`) or the next at the top of
    /// the screen. `false` when there is none that way: the far side marks
    /// no prompts (OSC 133), a full-screen program is up, or this was the
    /// last.
    pub fn jump_to_prompt(&mut self, older: bool) -> bool {
        if self.display.is_alternate_screen() {
            return false;
        }
        let moved = self.display.jump_to_prompt(older, self.scrollback_limit);
        if moved {
            self.moved();
        }
        moved
    }

    /// The output of the command before the prompt the cursor is at, as
    /// text. `None` when it printed nothing, or the far side marks no
    /// prompts.
    pub fn last_output(&mut self) -> Option<String> {
        if self.display.is_alternate_screen() {
            return None;
        }
        self.display.last_output()
    }

    /// The line the cursor waits on asks for a password, passphrase or PIN:
    /// what a frontend guards the keyboard for, since the far side's echo
    /// cannot be seen from here.
    pub fn asks_secret(&self) -> bool {
        let Some(cursor) = self.display.live_cursor() else { return false };
        let row = usize::from(cursor.row);
        let Some(line) = self.display.active_rows(self.size.columns, row..row + 1).pop() else {
            return false;
        };
        let mut before = String::new();
        let mut column = 0;
        for cell in &line.cells {
            if column >= cursor.column {
                break;
            }
            before.push_str(&cell.text);
            column += u16::from(cell.width.max(1));
        }
        crate::secret::asks(&before)
    }

    /// The bell and the notifications the program asked for since the
    /// last call, oldest first.
    pub fn take_notices(&mut self) -> Vec<Notice> {
        self.notices.take()
    }

    /// The work the program says it is doing; `None` once it says it is
    /// done, or never said.
    pub fn progress(&self) -> Option<Progress> {
        self.progress
    }

    /// Looks for `needle` on the screen and in its history, and moves the
    /// viewport to the newest match. `None` or an empty needle stops
    /// looking and leaves the viewport where it is.
    pub fn find(&mut self, needle: Option<&str>) -> Found {
        let found = self.display.find(needle);
        self.moved();
        found
    }

    /// Moves to the next match toward older output (`older`) or newer,
    /// wrapping past the last.
    pub fn find_step(&mut self, older: bool) -> Found {
        let found = self.display.find_step(older);
        self.moved();
        found
    }

    /// Where the search stands, counting what was written since it began.
    pub fn found(&mut self) -> Found {
        self.display.found()
    }

    /// The matches on the rows in view, for a frontend to mark.
    pub fn found_in_view(&mut self) -> FoundInView {
        self.display.found_in_view()
    }

    /// The viewport may have moved under the frontend: everything is drawn again.
    fn moved(&mut self) {
        self.pending_full_damage = true;
        self.dirty = true;
    }

    /// A snapshot of the visible screen.
    pub fn screen(&self) -> Screen {
        let display = self.display.snapshot();
        let rows = display.rows().iter().map(|line| line.to_vec()).collect();
        Screen::new(self.size, display.cursor(), self.modes(), self.viewport(), rows)
    }

    /// One row of the visible viewport.
    pub fn cells_for_row(&self, row: u16) -> Vec<Cell> {
        self.display
            .snapshot()
            .rows()
            .get(usize::from(row))
            .map_or_else(Vec::new, |line| line.to_vec())
    }

    /// Damage since the last call, and the rows that damage names.
    ///
    /// One lock, one answer. A consumer that took the damage and then read
    /// the screen would copy every row to find the few that changed.
    pub fn take_frame_delta(&mut self) -> FrameDelta {
        let changes = self.take_changes();
        let images = self.images();
        let full = matches!(changes.screen, ScreenDamage::Full);
        if full {
            return FrameDelta {
                full: Some(self.screen()),
                rows: Vec::new(),
                cursor: self.display.snapshot().cursor(),
                title: self.title.clone(),
                viewport: self.viewport(),
                modes: self.modes(),
                size: self.size,
                images,
            };
        }
        let indexes: Vec<u16> = match changes.screen {
            ScreenDamage::Rows(spans) => {
                let mut rows: Vec<u16> = spans.into_iter().map(|span| span.row).collect();
                rows.sort_unstable();
                rows.dedup();
                rows
            }
            ScreenDamage::None | ScreenDamage::Full => Vec::new(),
        };
        let rows = indexes.into_iter().map(|row| (row, self.cells_for_row(row))).collect();
        FrameDelta {
            full: None,
            rows,
            cursor: self.display.snapshot().cursor(),
            title: self.title.clone(),
            viewport: self.viewport(),
            modes: self.modes(),
            size: self.size,
            images,
        }
    }

    /// Drops history above `keep` lines and stops it growing back.
    ///
    /// The live screen stays. A viewport parked in the lines that went away
    /// is clamped by the engine. The alternate screen's grid has no history
    /// of its own; the primary grid is capped the next time it is showing.
    pub fn release_history(&mut self, keep: usize) {
        self.scrollback_limit = keep;
        if self.history.as_ref().is_none_or(|capture| !capture.reflowed) {
            self.display.set_scrollback_limit(Some(keep));
        }
        self.display.cap_viewport(keep);
        self.pending_full_damage = true;
        self.dirty = true;
    }

    fn take_screen_damage(&mut self) -> ScreenDamage {
        let forced_full = std::mem::take(&mut self.pending_full_damage);
        if !std::mem::take(&mut self.dirty) && !forced_full {
            return ScreenDamage::None;
        }
        let display = self.display.snapshot();
        let cursor = display.cursor();
        let screen_switched = self
            .last_modes
            .is_some_and(|modes| modes.alternate_screen != self.display.is_alternate_screen());
        if forced_full || screen_switched || !self.shadow.has_size(self.size) {
            self.shadow.replace(display.rows(), self.size);
            return ScreenDamage::Full;
        }

        let mut spans = self.shadow.changed(display.rows());
        if self.last_cursor != Some(cursor) {
            for cursor in
                self.last_cursor.into_iter().chain([cursor]).filter(|cursor| cursor.visible)
            {
                let Position { row, column } = cursor.position;
                include(&mut spans, RowSpan { row, first_column: column, last_column: column });
            }
        }
        if spans.is_empty() {
            ScreenDamage::None
        } else {
            spans.sort_unstable_by_key(|span| span.row);
            ScreenDamage::Rows(spans)
        }
    }
}

/// Adds `span` to the damage, widening the row's span when it already has one.
fn include(spans: &mut Vec<RowSpan>, span: RowSpan) {
    match spans.iter_mut().find(|existing| existing.row == span.row) {
        Some(existing) => {
            existing.first_column = existing.first_column.min(span.first_column);
            existing.last_column = existing.last_column.max(span.last_column);
        }
        None => spans.push(span),
    }
}

impl std::fmt::Debug for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminal")
            .field("size", &self.size)
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

/// Reply to color queries only for colors the frontend supplies. Clipboard
/// The main screen a full-screen program covers, drawn from the top with
/// the cursor left where it was, so the program's own switch saves it.
fn covered_screen(rows: &[HistoryRow], cursor: Option<Position>) -> Vec<u8> {
    let mut text = String::from("\x1b[H");
    text.push_str(&crate::history::row_text(rows));
    // The last row's line ending would scroll the top row away.
    if text.ends_with("\r\n") {
        text.truncate(text.len() - 2);
    }
    if let Some(cursor) = cursor {
        text.push_str(&format!("\x1b[{};{}H", cursor.row + 1, cursor.column + 1));
    }
    text.into_bytes()
}

/// reads never go to a producer, even if an engine emits an empty reply.
fn reply_allowed(palette: Option<Palette>, reply: &[u8]) -> bool {
    let Some(body) = reply.strip_prefix(b"\x1b]") else { return true };
    let mut fields = body.split(|&byte| byte == b';');
    match fields.next() {
        Some(b"52") => false,
        Some(b"10" | b"11" | b"12") => palette.is_some(),
        Some(b"4") => {
            palette.is_some()
                && fields
                    .next()
                    .and_then(|index| std::str::from_utf8(index).ok()?.parse::<u8>().ok())
                    .is_some_and(|index| index < 16)
        }
        _ => true,
    }
}
