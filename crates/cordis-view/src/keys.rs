//! A key as a toolkit names it, to what the terminal is sent.
//!
//! The rules: a control chord is built from the base letter; Option is
//! Meta where the host says it is, and otherwise types what the layout puts
//! on it; Command is the application's. The engine encodes the result
//! against the far side's modes.

use cordis_core::terminal::{Input, Key, KeyAction, KeyEvent, Modifiers};

/// Which Option keys are Meta — send ESC and the key — rather than typing
/// the layout's character. A German Mac types `@` with Option+L, and needs
/// Option for it; a US one types `¬`, and is better served by Meta. The
/// host decides; a keyboard with no Option has Alt, which is Meta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OptionAsMeta {
    pub left: bool,
    pub right: bool,
}

impl OptionAsMeta {
    pub const NEITHER: Self = Self { left: false, right: false };
    pub const BOTH: Self = Self { left: true, right: true };
}

impl Default for OptionAsMeta {
    fn default() -> Self {
        Self::BOTH
    }
}

/// The parts of a keystroke the mapping reads. `key` is the name of the key
/// without modifiers, as GPUI names it; `key_char` is the text the layout
/// produced with them.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stroke<'a> {
    pub key: &'a str,
    pub key_char: Option<&'a str>,
    pub shift: bool,
    pub alt: bool,
    /// Which Option keys are down, where the platform says; neither is not
    /// knowing.
    pub left_alt: bool,
    pub right_alt: bool,
    pub control: bool,
    /// Command on a Mac, Windows on Windows.
    pub platform: bool,
    pub action: KeyAction,
}

impl Stroke<'_> {
    /// Whether the Option held is Meta under `meta`. Not knowing which is
    /// held, either side being Meta makes it so.
    fn meta(&self, meta: OptionAsMeta) -> bool {
        if !self.alt {
            return false;
        }
        if !self.left_alt && !self.right_alt {
            return meta.left || meta.right;
        }
        (self.left_alt && meta.left) || (self.right_alt && meta.right)
    }
}

/// `None` is a key the terminal does not take here: an application
/// shortcut, a key with no text and no name, or a character Option types,
/// which the input method delivers — dead keys composed — as text.
pub fn input(stroke: Stroke<'_>, option: OptionAsMeta) -> Option<Input> {
    if stroke.platform {
        return None;
    }
    let meta = stroke.meta(option);
    if let Some(key) = named(stroke.key) {
        let modifiers = Modifiers { shift: stroke.shift, alt: stroke.alt, control: stroke.control };
        return Some(Input::Key(KeyEvent {
            action: stroke.action,
            ..KeyEvent::new(key, modifiers)
        }));
    }
    if stroke.alt && !meta && !stroke.control {
        return None;
    }
    let modifiers = Modifiers { shift: stroke.shift, alt: meta, control: stroke.control };
    let base = match stroke.key {
        "space" => " ",
        other => other,
    };
    let unshifted = single(base);
    // A chord and Meta both want the key, not what the layout made of it —
    // Shift still makes a letter a capital.
    let event = if stroke.control || meta {
        let c = unshifted?;
        let capital = stroke.shift && c.is_lowercase();
        let c = if capital { c.to_uppercase().next().unwrap_or(c) } else { c };
        KeyEvent {
            consumed: Modifiers { shift: capital, ..Modifiers::NONE },
            unshifted: Some(unshifted?),
            action: stroke.action,
            ..KeyEvent::new(Key::Char(c), modifiers)
        }
    } else {
        let text = stroke.key_char.filter(|text| !text.is_empty()).unwrap_or(base);
        let Some(c) = single(text) else {
            // A grapheme of several scalars is composed text, not a key,
            // and has no release to report.
            return (stroke.action != KeyAction::Release && stroke.key_char == Some(text))
                .then(|| Input::Text(text.to_owned()));
        };
        KeyEvent {
            consumed: Modifiers { shift: stroke.shift, ..Modifiers::NONE },
            unshifted,
            action: stroke.action,
            ..KeyEvent::new(Key::Char(c), modifiers)
        }
    };
    Some(Input::Key(event))
}

/// The modifier keys that went down or came up between `before` and
/// `after`, each reported with what is held once it has: a program that
/// asked for every key hears them; for any other they send nothing.
pub fn modifier_keys(before: Modifiers, after: Modifiers) -> Vec<Input> {
    [
        (Key::Shift, before.shift, after.shift),
        (Key::Control, before.control, after.control),
        (Key::Alt, before.alt, after.alt),
    ]
    .into_iter()
    .filter(|(_, was, is)| was != is)
    .map(|(key, _, down)| {
        let action = if down { KeyAction::Press } else { KeyAction::Release };
        Input::Key(KeyEvent { action, ..KeyEvent::new(key, after) })
    })
    .collect()
}

/// `input` with `latch` held as well: a key the bar over a phone's keyboard
/// armed Control or Option for. A latch reaches one key; text composed of
/// several characters is sent as it is, and spends it all the same.
pub fn latched(input: Input, latch: Modifiers) -> Input {
    match input {
        Input::Key(event) => {
            Input::Key(KeyEvent { modifiers: event.modifiers.union(latch), ..event })
        }
        other => other,
    }
}

/// Whether `input` is one that spends a latch: a key going down, or text.
/// A key coming up, or a modifier on its own, is not the key it was armed for.
pub fn spends_latch(input: &Input) -> bool {
    match input {
        Input::Key(event) => {
            event.action != KeyAction::Release
                && !matches!(event.key, Key::Shift | Key::Control | Key::Alt)
        }
        _ => true,
    }
}

fn single(text: &str) -> Option<char> {
    let mut scalars = text.chars();
    match (scalars.next(), scalars.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

fn named(key: &str) -> Option<Key> {
    Some(match key {
        "enter" => Key::Enter,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "escape" => Key::Escape,
        "delete" => Key::Delete,
        "insert" => Key::Insert,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        _ => {
            let number: u8 = key.strip_prefix('f')?.parse().ok()?;
            if !(1..=20).contains(&number) {
                return None;
            }
            Key::Function(number)
        }
    })
}

#[cfg(test)]
mod tests;
