//! A key press out to bytes, by Ghostty's key encoder.
//!
//! What a key sends depends on what the far side asked for: legacy xterm
//! sequences, xterm's modifyOtherKeys, or the Kitty keyboard protocol with
//! its press, repeat and release reports. The engine that answered the
//! program's query for those modes is the one that encodes against them,
//! so the two never disagree (spec §12).

use ghostty_vt::key::{Action, Encoder, Event, Key as Physical, KittyKeyFlags, Mods, OptionAsAlt};

use crate::input::{Key, KeyAction, KeyEvent, Modifiers};
use crate::screen::Modes;

/// The keyboard modes the far side set, as an encoder needs them: a
/// snapshot, so a key is encoded without waiting on the parser.
///
/// Opaque: what each one means is the engine's business.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keyboard {
    pub(crate) keypad_application: bool,
    pub(crate) ignore_keypad_with_numlock: bool,
    pub(crate) alt_esc_prefix: bool,
    pub(crate) backarrow: bool,
    pub(crate) modify_other_keys: bool,
    pub(crate) kitty: u8,
}

impl Default for Keyboard {
    /// A terminal nobody has changed: Alt prefixes ESC and Num Lock keeps
    /// the keypad numeric (DEC modes 1036 and 1035 are set from the start),
    /// and nothing else is on.
    fn default() -> Self {
        Self {
            keypad_application: false,
            ignore_keypad_with_numlock: true,
            alt_esc_prefix: true,
            backarrow: false,
            modify_other_keys: false,
            kitty: 0,
        }
    }
}

/// Function keys past F20 have no legacy sequence a program expects: xterm's
/// terminfo stops there, and the engine's F21–F25 would be bytes nobody
/// reads. The Kitty protocol names them, up to F25.
const LAST_LEGACY_FUNCTION_KEY: u8 = 20;
const LAST_FUNCTION_KEY: u8 = 25;

pub(crate) fn encode(event: &KeyEvent, modes: Modes) -> Vec<u8> {
    let keyboard = modes.keyboard;
    let legacy = keyboard.kitty == 0 && !keyboard.modify_other_keys;
    if let Key::Function(n) = event.key {
        let last = if legacy { LAST_LEGACY_FUNCTION_KEY } else { LAST_FUNCTION_KEY };
        if !(1..=last).contains(&n) {
            return Vec::new();
        }
    }
    if legacy && let Some(byte) = ambiguous_control(event) {
        return byte;
    }
    // Both only fail to allocate. A key that cannot be encoded is not sent,
    // as one with no encoding is not.
    let (Ok(mut encoder), Ok(mut key)) = (Encoder::new(), Event::new()) else {
        return Vec::new();
    };
    configure(&mut encoder, modes);
    describe(&mut key, event);
    let mut out = Vec::new();
    match encoder.encode_to_vec(&key, &mut out) {
        Ok(()) => out,
        Err(_) => Vec::new(),
    }
}

/// Control+I, Control+M, Control+[ and Control+Shift+letter to a program
/// that asked for no keyboard protocol: the control byte every terminal
/// sends — Tab, Return, Escape, `^A` for Control+Shift+A — Alt prefixing
/// ESC as it does any chord.
///
/// Ghostty's legacy encoder writes these in CSI u whatever the far side
/// asked for, so Tab is never mistaken for Control+I. A shell that did not
/// ask reads that as text, and Control+[ is how many people press Escape.
/// Once the far side asks — Kitty, or modifyOtherKeys — the engine tells
/// them apart.
fn ambiguous_control(event: &KeyEvent) -> Option<Vec<u8>> {
    let Key::Char(c) = event.key else { return None };
    let held = event.modifiers;
    if !held.control || event.action == KeyAction::Release {
        return None;
    }
    let byte = match c.to_ascii_lowercase() {
        'i' => 0x09,
        'm' => 0x0d,
        letter @ 'a'..='z' if held.shift => letter as u8 - b'a' + 1,
        '[' if !held.shift => 0x1b,
        _ => return None,
    };
    Some(if held.alt { vec![0x1b, byte] } else { vec![byte] })
}

fn configure(encoder: &mut Encoder, modes: Modes) {
    let keyboard = modes.keyboard;
    encoder
        .set_cursor_key_application(modes.application_cursor_keys)
        .set_keypad_key_application(keyboard.keypad_application)
        .set_ignore_keypad_with_numlock(keyboard.ignore_keypad_with_numlock)
        .set_alt_esc_prefix(keyboard.alt_esc_prefix)
        .set_backarrow_key_mode(keyboard.backarrow)
        .set_modify_other_keys_state_2(keyboard.modify_other_keys)
        .set_kitty_flags(KittyKeyFlags::from_bits_retain(keyboard.kitty))
        // Alt that reaches here is Alt. Which Option key is Meta, and which
        // types the layout's characters, was decided where the key was
        // read; an Option spent on a character arrives as `consumed`.
        .set_macos_option_as_alt(OptionAsAlt::True);
}

fn describe(key: &mut Event, event: &KeyEvent) {
    key.set_action(match event.action {
        KeyAction::Press => Action::Press,
        KeyAction::Repeat => Action::Repeat,
        KeyAction::Release => Action::Release,
    })
    .set_mods(mods(event.modifiers))
    .set_consumed_mods(mods(event.consumed));
    match event.key {
        Key::Char(c) => {
            let unshifted = event.unshifted.unwrap_or_else(|| lowercase(c));
            key.set_key(physical_char(unshifted).unwrap_or(Physical::Unidentified))
                .set_unshifted_codepoint(unshifted)
                // A control character is the key's to derive, not text.
                .set_utf8((!c.is_control()).then(|| c.to_string()));
        }
        named => {
            key.set_key(physical(named)).set_utf8(None::<String>);
        }
    }
}

fn mods(modifiers: Modifiers) -> Mods {
    let mut mods = Mods::empty();
    mods.set(Mods::SHIFT, modifiers.shift);
    mods.set(Mods::ALT, modifiers.alt);
    mods.set(Mods::CTRL, modifiers.control);
    mods
}

/// `c` without Shift, where that is one character.
fn lowercase(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(lower), None) => lower,
        _ => c,
    }
}

fn physical(key: Key) -> Physical {
    match key {
        Key::Char(c) => physical_char(c).unwrap_or(Physical::Unidentified),
        Key::Enter => Physical::Enter,
        Key::Tab => Physical::Tab,
        Key::Backspace => Physical::Backspace,
        Key::Escape => Physical::Escape,
        Key::Delete => Physical::Delete,
        Key::Insert => Physical::Insert,
        Key::Up => Physical::ArrowUp,
        Key::Down => Physical::ArrowDown,
        Key::Left => Physical::ArrowLeft,
        Key::Right => Physical::ArrowRight,
        Key::Home => Physical::Home,
        Key::End => Physical::End,
        Key::PageUp => Physical::PageUp,
        Key::PageDown => Physical::PageDown,
        Key::Function(n) => offset(Physical::F1, n.saturating_sub(1)),
        Key::Shift => Physical::ShiftLeft,
        Key::Control => Physical::ControlLeft,
        Key::Alt => Physical::AltLeft,
    }
}

/// The key that types `c` unshifted on a US layout: what the encoder names a
/// key by when the text alone does not say, as Ghostty's own frontends do.
fn physical_char(c: char) -> Option<Physical> {
    Some(match c {
        'a'..='z' => offset(Physical::A, c as u8 - b'a'),
        '0'..='9' => offset(Physical::Digit0, c as u8 - b'0'),
        ' ' => Physical::Space,
        '`' => Physical::Backquote,
        '\\' => Physical::Backslash,
        '[' => Physical::BracketLeft,
        ']' => Physical::BracketRight,
        ',' => Physical::Comma,
        '=' => Physical::Equal,
        '-' => Physical::Minus,
        '.' => Physical::Period,
        '\'' => Physical::Quote,
        ';' => Physical::Semicolon,
        '/' => Physical::Slash,
        _ => return None,
    })
}

/// The key `steps` after `first` in a run the engine numbers consecutively.
fn offset(first: Physical, steps: u8) -> Physical {
    Physical::try_from(first as i32 + i32::from(steps)).unwrap_or(Physical::Unidentified)
}
