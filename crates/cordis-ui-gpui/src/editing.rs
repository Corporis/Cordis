//! What a key does to a one-line field, and the field's undo.
//!
//! The Mac text field's keys: arrows, ⌥ for words, ⌘ for the line, ⌘Z and
//! ⇧⌘Z, the clipboard chords, and the Emacs keys AppKit gives every field.
//! On top, the Readline aliases a terminal user expects: ⌥B,
//! ⌥F and ⌥D, ⌃W, ⌃U, ⌃_, ⌃G for Escape and ⌃M or ⌃J for Return.
//! Windows also uses its Ctrl conventions for the clipboard, undo, and words.

use gpui::Keystroke;

use cordis_ui::Line;

/// The Edit menu's verbs. A focused field answers them; when none is
/// focused they reach whoever registered them for the window.
pub mod edit {
    gpui::actions!(cordis_ui, [Undo, Redo, Cut, Copy, Paste, SelectAll]);
}

/// Where a move or a delete goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Toward {
    Left,
    Right,
    WordLeft,
    WordRight,
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Op {
    Submit,
    Cancel,
    /// `true` extends the selection.
    Move(Toward, bool),
    Delete(Toward),
    /// The word the caret is in or after: the touch menu's Select.
    SelectWord,
    SelectAll,
    Copy,
    Cut,
    Paste,
    Undo,
    Redo,
}

/// What `keystroke` asks of a field, or `None` for a key it leaves alone:
/// typing, which the input handler takes, and chords that are the window's.
pub(crate) fn op(keystroke: &Keystroke) -> Option<Op> {
    let m = keystroke.modifiers;
    let key = keystroke.key.as_str();
    if m.control && !m.platform && !m.alt {
        if cfg!(windows)
            && let Some(edit) = windows_control(key, m.shift)
        {
            return Some(edit);
        }
        return control(key, m.shift);
    }
    if m.alt && !m.platform && !m.control {
        return option(key, m.shift);
    }
    if m.platform && !m.control && !m.alt {
        return command(key, m.shift);
    }
    if m.control || m.alt || m.platform {
        return None;
    }
    if cfg!(windows) && m.shift {
        match key {
            "insert" => return Some(Op::Paste),
            "delete" => return Some(Op::Cut),
            _ => {}
        }
    }
    plain(key, m.shift)
}

fn windows_control(key: &str, shift: bool) -> Option<Op> {
    Some(match key {
        "left" => Op::Move(Toward::WordLeft, shift),
        "right" => Op::Move(Toward::WordRight, shift),
        "home" => Op::Move(Toward::Start, shift),
        "end" => Op::Move(Toward::End, shift),
        "z" if shift => Op::Redo,
        _ if shift => return None,
        "a" => Op::SelectAll,
        "c" | "insert" => Op::Copy,
        "x" => Op::Cut,
        "v" => Op::Paste,
        "z" => Op::Undo,
        "y" => Op::Redo,
        "backspace" => Op::Delete(Toward::WordLeft),
        "delete" => Op::Delete(Toward::WordRight),
        _ => return None,
    })
}

fn plain(key: &str, shift: bool) -> Option<Op> {
    Some(match key {
        "enter" => Op::Submit,
        "escape" => Op::Cancel,
        "backspace" => Op::Delete(Toward::Left),
        "delete" => Op::Delete(Toward::Right),
        "left" => Op::Move(Toward::Left, shift),
        "right" => Op::Move(Toward::Right, shift),
        "home" | "up" => Op::Move(Toward::Start, shift),
        "end" | "down" => Op::Move(Toward::End, shift),
        _ => return None,
    })
}

fn command(key: &str, shift: bool) -> Option<Op> {
    Some(match key {
        "left" => Op::Move(Toward::Start, shift),
        "right" => Op::Move(Toward::End, shift),
        "up" => Op::Move(Toward::Start, shift),
        "down" => Op::Move(Toward::End, shift),
        "backspace" => Op::Delete(Toward::Start),
        "delete" => Op::Delete(Toward::End),
        "a" if !shift => Op::SelectAll,
        "c" if !shift => Op::Copy,
        "x" if !shift => Op::Cut,
        "v" if !shift => Op::Paste,
        "z" if shift => Op::Redo,
        "z" => Op::Undo,
        _ => return None,
    })
}

fn option(key: &str, shift: bool) -> Option<Op> {
    Some(match key {
        "left" | "b" => Op::Move(Toward::WordLeft, shift),
        "right" | "f" => Op::Move(Toward::WordRight, shift),
        "backspace" => Op::Delete(Toward::WordLeft),
        "delete" | "d" if !shift => Op::Delete(Toward::WordRight),
        _ => return None,
    })
}

fn control(key: &str, shift: bool) -> Option<Op> {
    Some(match key {
        "_" => Op::Undo,
        "-" if shift => Op::Undo,
        _ if shift => return None,
        "a" => Op::Move(Toward::Start, false),
        "e" => Op::Move(Toward::End, false),
        "b" => Op::Move(Toward::Left, false),
        "f" => Op::Move(Toward::Right, false),
        "d" => Op::Delete(Toward::Right),
        "h" => Op::Delete(Toward::Left),
        "k" => Op::Delete(Toward::End),
        "w" => Op::Delete(Toward::WordLeft),
        "u" => Op::Delete(Toward::Start),
        "g" => Op::Cancel,
        "m" | "j" => Op::Submit,
        _ => return None,
    })
}

pub(crate) fn move_to(line: &mut Line, toward: Toward, extend: bool) {
    match toward {
        Toward::Left => line.left(extend),
        Toward::Right => line.right(extend),
        Toward::WordLeft => line.word_left(extend),
        Toward::WordRight => line.word_right(extend),
        Toward::Start => line.home(extend),
        Toward::End => line.end(extend),
    }
}

pub(crate) fn delete(line: &mut Line, toward: Toward) {
    match toward {
        Toward::Left => line.backspace(),
        Toward::Right => line.delete(),
        Toward::WordLeft => line.delete_word_backward(),
        Toward::WordRight => line.delete_word_forward(),
        Toward::Start => line.delete_to_start(),
        Toward::End => line.delete_to_end(),
    }
}

/// How many steps back a field keeps.
const DEPTH: usize = 100;

/// The field's earlier states. A run of typing is one step, as on a Mac.
#[derive(Default)]
pub(crate) struct History {
    undo: Vec<Line>,
    redo: Vec<Line>,
    typing: bool,
}

impl History {
    /// Before an edit: `line` as it stands is a step back. Typing after
    /// typing joins the step already kept.
    pub(crate) fn record(&mut self, line: &Line, typing: bool) {
        if typing && self.typing {
            return;
        }
        self.typing = typing;
        self.redo.clear();
        if self.undo.last() != Some(line) {
            self.undo.push(line.clone());
            if self.undo.len() > DEPTH {
                self.undo.remove(0);
            }
        }
    }

    /// The caret moved: the next typing is a step of its own.
    pub(crate) fn settle(&mut self) {
        self.typing = false;
    }

    pub(crate) fn undo(&mut self, line: &Line) -> Option<Line> {
        self.typing = false;
        let back = self.undo.pop()?;
        self.redo.push(line.clone());
        Some(back)
    }

    pub(crate) fn redo(&mut self, line: &Line) -> Option<Line> {
        self.typing = false;
        let forward = self.redo.pop()?;
        self.undo.push(line.clone());
        Some(forward)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &'static str) -> Option<Op> {
        op(&Keystroke::parse(text).expect("keystroke"))
    }

    #[test]
    fn mac_and_readline_keys_name_their_edits() {
        assert_eq!(key("alt-left"), Some(Op::Move(Toward::WordLeft, false)));
        assert_eq!(key("alt-shift-f"), Some(Op::Move(Toward::WordRight, true)));
        assert_eq!(key("alt-backspace"), Some(Op::Delete(Toward::WordLeft)));
        assert_eq!(key("alt-d"), Some(Op::Delete(Toward::WordRight)));
        assert_eq!(key("cmd-backspace"), Some(Op::Delete(Toward::Start)));
        assert_eq!(key("cmd-shift-left"), Some(Op::Move(Toward::Start, true)));
        assert_eq!(key("cmd-z"), Some(Op::Undo));
        assert_eq!(key("cmd-shift-z"), Some(Op::Redo));
        assert_eq!(key("cmd-x"), Some(Op::Cut));
        assert_eq!(key("ctrl-w"), Some(Op::Delete(Toward::WordLeft)));
        assert_eq!(key("ctrl-u"), Some(Op::Delete(Toward::Start)));
        let underscore = Keystroke {
            modifiers: gpui::Modifiers { control: true, shift: true, ..Default::default() },
            key: "-".into(),
            key_char: None,
        };
        assert_eq!(op(&underscore), Some(Op::Undo));
        assert_eq!(key("ctrl-g"), Some(Op::Cancel));
        assert_eq!(key("ctrl-j"), Some(Op::Submit));
        let select = if cfg!(windows) { Op::SelectAll } else { Op::Move(Toward::Start, false) };
        assert_eq!(key("ctrl-a"), Some(select));
    }

    #[test]
    fn window_chords_and_typing_are_left_alone() {
        for text in ["cmd-t", "cmd-shift-o", "ctrl-p", "alt-cmd-left", "a", "shift-a"] {
            assert_eq!(key(text), None, "{text}");
        }
    }

    #[test]
    fn a_run_of_typing_is_one_step_and_redo_follows_undo() {
        let mut history = History::default();
        let mut line = Line::selected("");
        for text in ["l", "o", "g"] {
            history.record(&line, true);
            line.insert(text);
        }
        history.record(&line, false);
        line.backspace();
        let back = history.undo(&line).expect("before the delete");
        assert_eq!(back.text(), "log");
        let back = history.undo(&back).expect("before the typing");
        assert_eq!(back.text(), "");
        assert!(history.undo(&back).is_none());
        let forward = history.redo(&back).expect("the typing");
        assert_eq!(forward.text(), "log");
    }
}
