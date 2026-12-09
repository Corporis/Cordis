//! Terminal engine boundary.
//!
//! Terminal bytes produce screen state and incremental damage. Semantic input
//! is encoded as bytes in the other direction. Ghostty owns the display and
//! input modes, history, links and terminal replies. Its types stay behind this
//! crate's boundary (§6, §12).
//!
//! This crate is headless and must stay that way: no network, no GPU, no
//! windowing. See [`NO_SSH_DEPENDENCY`].

mod damage;
mod directory;
mod find;
mod ghostty;
mod history;
mod input;
mod keyboard;
mod link;
mod notice;
mod palette;
mod screen;
mod scroll;
mod secret;
mod shadow;
mod size;
mod style;
mod terminal;

pub use damage::{Changes, RowSpan, ScreenDamage};
pub use find::{Found, FoundInView, FoundSpan};
pub use ghostty::{ImagePixels, TerminalImage};
pub use history::{HistoryEvent, HistoryRow};
pub use input::{Input, Key, KeyAction, KeyEvent, Modifiers, PointerButton, PointerPhase};
pub use keyboard::Keyboard;
pub use link::{Link, LinkSpan, LinkTarget};
pub use notice::{Notice, Progress};
pub use palette::{Palette, Rgb};
pub use screen::{Cell, Cursor, CursorShape, Modes, MouseEncoding, MouseMotion, Screen};
pub use scroll::{Scroll, Viewport};
pub use size::{Position, ScreenSize};
pub use style::{Color, NamedColor, Style, Underline};
pub use terminal::{FrameDelta, Options, Terminal};

/// The byte-stream boundary in executable form.
///
/// `cordis-terminal` must never reach a network. Anything that feeds it —
/// an SSH shell, a tmux pane, a recording, a serial port — is the caller's
/// concern. The guarantee is checked by `cargo tree` in CI and asserted here
/// so the reason travels with the code (spec §3, §8).
pub const NO_SSH_DEPENDENCY: &str = "cordis-terminal links no SSH symbol; producers feed it bytes";

/// The VT engine used by this crate, for diagnostics and about screens.
pub fn engine_description() -> &'static str {
    // The pin in the workspace `Cargo.toml` is the authority; the crate
    // publishes no version constant to read instead.
    "libghostty-vt 1.0.1"
}
