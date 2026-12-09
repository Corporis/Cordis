//! Semantic input out to the byte stream.
//!
//! What a key press means on the wire depends on terminal state — the same
//! arrow key is `ESC [ A` or `ESC O A` depending on a mode the remote program
//! set, and a program that asked for the Kitty keyboard protocol hears every
//! key in it — which is why encoding is a method on [`Terminal`] rather than
//! a free function (spec §12). Keys are the engine's to encode
//! ([`crate::keyboard`]); these types keep its own out of the contract.
//!
//! [`Terminal`]: crate::Terminal

use crate::screen::{Modes, MouseEncoding, MouseMotion};

/// A key, named by what it is rather than by a scancode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A character the person typed, already composed: input methods, dead
    /// keys and combining marks are resolved before this point.
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Delete,
    Insert,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    /// F1 upwards. Numbers beyond what terminals define encode as nothing.
    Function(u8),
    /// A modifier key itself, pressed or let go. Nothing is sent for one
    /// unless the far side asked the Kitty protocol to report every key.
    Shift,
    Control,
    Alt,
}

/// Which modifiers were held.
///
/// No `command`: terminals do not send it, and a field that encoded to nothing
/// would be a promise we do not keep. On Apple keyboards Option is `alt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    pub control: bool,
}

impl Modifiers {
    pub const NONE: Self = Self { shift: false, alt: false, control: false };

    pub fn control() -> Self {
        Self { control: true, ..Self::NONE }
    }

    pub fn alt() -> Self {
        Self { alt: true, ..Self::NONE }
    }

    pub fn shift() -> Self {
        Self { shift: true, ..Self::NONE }
    }

    /// Held in either.
    pub fn union(self, other: Self) -> Self {
        Self {
            shift: self.shift || other.shift,
            alt: self.alt || other.alt,
            control: self.control || other.control,
        }
    }
}

/// Whether a key went down, is held down, or came up. Only the Kitty
/// protocol, asked for, reports anything but a press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyAction {
    #[default]
    Press,
    Repeat,
    Release,
}

/// A key as the keyboard reported it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub modifiers: Modifiers,
    /// Of `modifiers`, those the layout spent making the character: Shift
    /// for `A`, Option for `@` on a German Mac. A spent modifier is not also
    /// a chord — `@` is not Alt+`@`.
    pub consumed: Modifiers,
    /// The character the key makes with nothing held: `a` for `A`. The
    /// Kitty protocol names a key by it. `None` is the character itself,
    /// in lower case.
    pub unshifted: Option<char>,
    pub action: KeyAction,
}

impl KeyEvent {
    /// `key` pressed with `modifiers` held, none of them spent.
    pub fn new(key: Key, modifiers: Modifiers) -> Self {
        Self {
            key,
            modifiers,
            consumed: Modifiers::NONE,
            unshifted: None,
            action: KeyAction::Press,
        }
    }

    /// The same key, `action` instead.
    pub fn with_action(self, action: KeyAction) -> Self {
        Self { action, ..self }
    }
}

/// A mouse button, named by what it is.
///
/// `None` is motion with nothing held down, which only any-event tracking
/// asks to hear. The wheel is a button of its own: programs read it as
/// button 64 or 65, not as a press of the left button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerButton {
    Left,
    Middle,
    Right,
    None,
    WheelUp,
    WheelDown,
}

/// Where in a click this report sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerPhase {
    Press,
    Release,
    Move,
}

/// Something the person did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Key(KeyEvent),
    /// Text arriving all at once rather than typed.
    Paste(String),
    /// Text the platform composed — an input method's output, a grapheme
    /// built from several scalars — sent as itself.
    ///
    /// Not bracketed: bracketed paste tells a program text was *pasted*, and
    /// this was typed.
    Text(String),
    /// A pointer event, in cells of the visible grid, counted from the top left.
    ///
    /// Column and row are zero-based. Encoding adds one, which is what the
    /// protocols number. An event the current mouse mode does not want
    /// encodes as nothing.
    Pointer {
        button: PointerButton,
        phase: PointerPhase,
        column: u16,
        row: u16,
        modifiers: Modifiers,
    },
}

impl Input {
    pub fn key(key: Key) -> Self {
        Self::chord(key, Modifiers::NONE)
    }

    /// `key` pressed with `modifiers` held.
    pub fn chord(key: Key, modifiers: Modifiers) -> Self {
        Self::Key(KeyEvent::new(key, modifiers))
    }

    pub fn character(c: char) -> Self {
        Self::key(Key::Char(c))
    }

    /// What a person typed as `text`, with `modifiers` held.
    ///
    /// One scalar is a key, encoded against the modes the remote program
    /// set. More is composed text — no terminal defines an encoding for
    /// "é as one keystroke with Control held" — so the modifiers are dropped
    /// rather than used to invent bytes the far side never expects, and the
    /// text is sent as itself. The platform keyboard layer resolved the
    /// grapheme before it got here; splitting it back into a `char` would
    /// break exactly the input methods people rely on.
    ///
    /// Shift, held, made the text what it is: it is spent on it.
    pub fn typed(text: &str, modifiers: Modifiers) -> Self {
        let mut scalars = text.chars();
        match (scalars.next(), scalars.next()) {
            (Some(c), None) => Self::Key(KeyEvent {
                consumed: Modifiers { shift: modifiers.shift, ..Modifiers::NONE },
                ..KeyEvent::new(Key::Char(c), modifiers)
            }),
            _ => Self::Text(text.to_owned()),
        }
    }

    /// The bytes this input is under `modes`.
    ///
    /// For a caller that keeps its own copy of the modes rather than asking
    /// the terminal each time — a session encoding a keystroke while the
    /// engine is busy parsing must not wait for the parse to finish.
    pub fn encode(&self, modes: Modes) -> Vec<u8> {
        encode(self, modes)
    }
}

/// The marker a program watches for to know a paste ended.
/// `ESC[200~` and `ESC[201~`, what a bracketed paste adds to its text.
const PASTE_BRACKETS: usize = 12;

pub(crate) fn encode(input: &Input, modes: Modes) -> Vec<u8> {
    match input {
        Input::Key(event) => crate::keyboard::encode(event, modes),
        Input::Paste(text) => encode_paste(text, modes),
        Input::Text(text) => text.as_bytes().to_vec(),
        Input::Pointer { button, phase, column, row, modifiers } => {
            encode_pointer(*button, *phase, *column, *row, *modifiers, modes)
        }
    }
}

/// A pointer report, in the protocol the far side asked for.
///
/// Empty when mouse tracking is off, and when the event is a motion the
/// active tracking level does not include. The caller treats empty as
/// "nothing to send", the same as a key with no encoding.
fn encode_pointer(
    button: PointerButton,
    phase: PointerPhase,
    column: u16,
    row: u16,
    modifiers: Modifiers,
    modes: Modes,
) -> Vec<u8> {
    if !modes.mouse_reporting {
        return Vec::new();
    }
    // The wheel is one report per notch. A release of it is not a protocol event.
    if matches!(button, PointerButton::WheelUp | PointerButton::WheelDown)
        && phase != PointerPhase::Press
    {
        return Vec::new();
    }
    let button_held =
        matches!(button, PointerButton::Left | PointerButton::Middle | PointerButton::Right);
    match (phase, modes.mouse_motion) {
        (PointerPhase::Move, MouseMotion::Any) => {}
        (PointerPhase::Move, MouseMotion::Drag) if button_held => {}
        (PointerPhase::Move, _) => return Vec::new(),
        _ => {}
    }

    // Legacy encodings report every release as button 3. SGR names the button
    // and changes the final byte instead.
    let mut code = if phase == PointerPhase::Release && modes.mouse_encoding != MouseEncoding::Sgr {
        3
    } else {
        match button {
            PointerButton::Left => 0,
            PointerButton::Middle => 1,
            PointerButton::Right => 2,
            PointerButton::None => 3,
            PointerButton::WheelUp => 64,
            PointerButton::WheelDown => 65,
        }
    };
    if phase == PointerPhase::Move {
        code += 32;
    }
    if modifiers.shift {
        code += 4;
    }
    if modifiers.alt {
        code += 8;
    }
    if modifiers.control {
        code += 16;
    }

    let column = axis(column, modes.mouse_encoding);
    let row = axis(row, modes.mouse_encoding);
    match modes.mouse_encoding {
        MouseEncoding::Sgr => {
            let end = if phase == PointerPhase::Release { b'm' } else { b'M' };
            let mut out = format!("\u{1b}[<{code};{column};{row}").into_bytes();
            out.push(end);
            out
        }
        MouseEncoding::Utf8 => {
            let mut out = b"\x1b[M".to_vec();
            out.extend(utf8_unit(code));
            out.extend(utf8_unit(column));
            out.extend(utf8_unit(row));
            out
        }
        MouseEncoding::Normal => {
            vec![0x1b, b'[', b'M', legacy(code), legacy(column), legacy(row)]
        }
    }
}

/// The farthest cell the single-byte protocol names: 223, plus 32, is 255.
const NORMAL_LAST: u16 = 223;
/// The farthest cell UTF-8 mode names: 2015, plus 32, is U+07FF, the last
/// two-byte character. xterm stops there; a three-byte one is read by
/// nobody as a coordinate.
const UTF8_LAST: u16 = 2015;

/// A 1-based coordinate, held to what the encoding can name.
fn axis(cell: u16, encoding: MouseEncoding) -> u16 {
    let one_based = cell.saturating_add(1);
    match encoding {
        MouseEncoding::Normal => one_based.min(NORMAL_LAST),
        MouseEncoding::Utf8 => one_based.min(UTF8_LAST),
        MouseEncoding::Sgr => one_based,
    }
}

fn legacy(value: u16) -> u8 {
    value.saturating_add(32).min(255) as u8
}

fn utf8_unit(value: u16) -> Vec<u8> {
    let shifted = u32::from(value.saturating_add(32));
    char::from_u32(shifted).map(|unit| unit.to_string().into_bytes()).unwrap_or_else(|| vec![b'?'])
}

/// Wraps pasted text so the far side can tell it from typing — but only when
/// the far side asked for that, because a program that did not ask would
/// receive the markers as literal text. Ghostty's encoder does it: control
/// bytes, ESC among them, become spaces, so no terminator survives to close
/// the bracket early (which is how a paste becomes command execution), and
/// an unbracketed line break — CRLF too — is the one Return that typing it
/// would send.
fn encode_paste(text: &str, modes: Modes) -> Vec<u8> {
    let mut data = if modes.bracketed_paste {
        text.as_bytes().to_vec()
    } else {
        text.replace("\r\n", "\n").into_bytes()
    };
    let mut out = vec![0; data.len() + PASTE_BRACKETS];
    match ghostty_vt::paste::encode(&mut data, modes.bracketed_paste, &mut out) {
        Ok(written) => {
            out.truncate(written);
            out
        }
        // The brackets are the only bytes it adds; a paste it cannot encode
        // is not sent rather than sent unsanitized.
        Err(_) => Vec::new(),
    }
}
