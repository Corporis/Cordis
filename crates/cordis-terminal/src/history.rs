//! Persisted row format and the display-only replay of saved rows.
use crate::Cell;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HistoryRow {
    pub columns: u16,
    pub wrapped: bool,
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone)]
pub enum HistoryEvent {
    Row(HistoryRow),
    /// An explicit clear-scrollback/reset also erases the disk history.
    Clear,
    /// Replace the live grid's reflowed tail on resize.
    Truncate(usize),
}

#[derive(Default)]
pub(crate) struct Capture {
    pub events: Vec<HistoryEvent>,
    pub main_screen: Vec<HistoryRow>,
    /// Where the cursor was on the main screen when a full-screen program
    /// covered it.
    pub main_cursor: Option<crate::Position>,
    pub main_history: usize,
    pub reflowed: bool,
    pub boundary: Boundary,
}

/// Boundaries at which the primary grid can become inaccessible or be cleared.
/// Ordinary text and terminal operations are executed and interpreted by Ghostty.
#[derive(Default)]
pub(crate) struct Boundary {
    escape: bool,
    csi: bool,
    params: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Checkpoint {
    Screen,
    ClearHistory,
    Reset,
}

impl Boundary {
    pub fn next(&mut self, bytes: &[u8]) -> Option<(usize, Checkpoint)> {
        for (index, &byte) in bytes.iter().enumerate() {
            let checkpoint = if byte == 0x1b {
                self.escape = true;
                self.csi = false;
                None
            } else if std::mem::take(&mut self.escape) {
                self.csi = matches!(byte, b'[' | 0x9b);
                self.params.clear();
                (byte == b'c').then_some(Checkpoint::Reset)
            } else if self.csi {
                match byte {
                    b'0'..=b'9' | b';' | b'?' if self.params.len() < 128 => {
                        self.params.push(byte);
                        None
                    }
                    0..=0x17 | 0x19 | 0x1c..=0x1f => None,
                    _ => {
                        self.csi = false;
                        match byte {
                            b'J' if parameter(&self.params) == Some(3) => {
                                Some(Checkpoint::ClearHistory)
                            }
                            b'h' | b'l' | b'r'
                                if self.params.strip_prefix(b"?").is_some_and(|params| {
                                    params
                                        .split(|&b| b == b';')
                                        .any(|p| matches!(parameter(p), Some(47 | 1047 | 1049)))
                                }) =>
                            {
                                Some(Checkpoint::Screen)
                            }
                            _ => None,
                        }
                    }
                }
            } else {
                None
            };
            if let Some(checkpoint) = checkpoint {
                return Some((index, checkpoint));
            }
        }
        None
    }
}

fn parameter(bytes: &[u8]) -> Option<u16> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

/// Produce only text and SGR from a structured archive. Never replay remote
/// OSC, device queries, input modes, or bytes that can reach a PTY.
pub(crate) fn display_bytes(rows: &[HistoryRow]) -> Vec<u8> {
    let mut out = row_text(rows);
    out.push_str("\x1b[0m\r\n── Session restored ──\r\n");
    out.into_bytes()
}

/// `rows` drawn from where the cursor is, each ended as it was: a row a
/// line wrapped out of runs on, any other ends with a new line.
pub(crate) fn row_text(rows: &[HistoryRow]) -> String {
    use crate::{Color as C, NamedColor as N, Underline};
    use std::fmt::Write;
    fn color(out: &mut String, value: C, foreground: bool) {
        let prefix = if foreground { 38 } else { 48 };
        match value {
            C::Rgb { red, green, blue } => {
                let _ = write!(out, "\x1b[{prefix};2;{red};{green};{blue}m");
            }
            C::Indexed(index) => {
                let _ = write!(out, "\x1b[{prefix};5;{index}m");
            }
            C::Named(named) => {
                let index = match named {
                    N::Black => 0,
                    N::Red => 1,
                    N::Green => 2,
                    N::Yellow => 3,
                    N::Blue => 4,
                    N::Magenta => 5,
                    N::Cyan => 6,
                    N::White => 7,
                    N::BrightBlack => 8,
                    N::BrightRed => 9,
                    N::BrightGreen => 10,
                    N::BrightYellow => 11,
                    N::BrightBlue => 12,
                    N::BrightMagenta => 13,
                    N::BrightCyan => 14,
                    N::BrightWhite => 15,
                    _ => {
                        return;
                    }
                };
                let _ = write!(out, "\x1b[{prefix};5;{index}m");
            }
        }
    }
    let mut out = String::new();
    for row in rows {
        let end = if row.wrapped {
            row.cells.len()
        } else {
            row.cells.iter().rposition(|cell| !cell.is_blank()).map_or(0, |index| index + 1)
        };
        let mut previous = None;
        for cell in &row.cells[..end] {
            if previous != Some(cell.style) {
                let s = cell.style;
                out.push_str("\x1b[0m");
                color(&mut out, s.foreground, true);
                color(&mut out, s.background, false);
                for (enabled, code) in [
                    (s.bold, 1),
                    (s.dim, 2),
                    (s.italic, 3),
                    (s.inverse, 7),
                    (s.hidden, 8),
                    (s.strikethrough, 9),
                ] {
                    if enabled {
                        let _ = write!(out, "\x1b[{code}m");
                    }
                }
                let underline = match s.underline {
                    Underline::None => 0,
                    Underline::Single => 1,
                    Underline::Double => 2,
                    Underline::Curly => 3,
                    Underline::Dotted => 4,
                    Underline::Dashed => 5,
                };
                if underline > 0 {
                    let _ = write!(out, "\x1b[4:{underline}m");
                }
                if let Some(c) = s.underline_color {
                    match c {
                        C::Rgb { red, green, blue } => {
                            let _ = write!(out, "\x1b[58:2::{red}:{green}:{blue}m");
                        }
                        C::Indexed(i) => {
                            let _ = write!(out, "\x1b[58:5:{i}m");
                        }
                        _ => {}
                    }
                }
                previous = Some(s);
            }
            out.extend(cell.text.chars().filter(|c| !c.is_control()));
        }
        if !row.wrapped {
            out.push_str("\x1b[0m\r\n");
        }
    }
    out
}
