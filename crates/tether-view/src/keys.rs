//! A key as a toolkit names it, to what the terminal is sent.
//!
//! The rules are the Mac app's (`KeyCaptureMac.input(for:)`): a control
//! chord is built from the base letter, Option is Meta, and Command is the
//! application's. The engine encodes the result against the far side's modes.

use tether_core::terminal::{Input, Key, Modifiers};

/// The parts of a keystroke the mapping reads. `key` is the name of the key
/// without modifiers, as GPUI names it; `key_char` is the text the layout
/// produced with them.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stroke<'a> {
    pub key: &'a str,
    pub key_char: Option<&'a str>,
    pub shift: bool,
    pub alt: bool,
    pub control: bool,
    /// Command on a Mac, Windows on Windows.
    pub platform: bool,
}

/// `None` is a key the terminal does not take: an application shortcut, or
/// a key with no text and no name.
pub fn input(stroke: Stroke<'_>) -> Option<Input> {
    if stroke.platform {
        return None;
    }
    let modifiers = Modifiers { shift: stroke.shift, alt: stroke.alt, control: stroke.control };
    Some(match named(stroke.key) {
        Some(key) => Input::Key { key, modifiers },
        None => Input::typed(&text(stroke)?, modifiers),
    })
}

/// `input` with `latch` held as well: a key the bar over a phone's keyboard
/// armed Control or Option for. A latch reaches one key; text composed of
/// several characters is sent as it is, and spends it all the same.
pub fn latched(input: Input, latch: Modifiers) -> Input {
    match input {
        Input::Key { key, modifiers } => Input::Key {
            key,
            modifiers: Modifiers {
                shift: modifiers.shift || latch.shift,
                alt: modifiers.alt || latch.alt,
                control: modifiers.control || latch.control,
            },
        },
        other => other,
    }
}

fn text(stroke: Stroke<'_>) -> Option<String> {
    let base = match stroke.key {
        "space" => " ",
        other => other,
    };
    // A chord and Option-as-Meta both want the letter, not what the layout made of it.
    let text = if stroke.control || stroke.alt {
        base
    } else {
        stroke.key_char.filter(|text| !text.is_empty()).unwrap_or(base)
    };
    (text.chars().count() == 1 || stroke.key_char == Some(text)).then(|| text.to_owned())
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
mod tests {
    use super::*;

    #[test]
    fn a_latch_holds_its_modifier_for_a_typed_letter() {
        let typed = latched(Input::typed("c", Modifiers::NONE), Modifiers::control());
        assert_eq!(typed, Input::Key { key: Key::Char('c'), modifiers: Modifiers::control() });
        let arrow = Input::Key { key: Key::Left, modifiers: Modifiers::shift() };
        let held = latched(arrow, Modifiers::alt());
        let both = Modifiers { shift: true, alt: true, control: false };
        assert_eq!(held, Input::Key { key: Key::Left, modifiers: both });
        // Composed text is not a key: it goes as it came.
        let text = Input::typed("日本", Modifiers::NONE);
        assert_eq!(latched(text.clone(), Modifiers::control()), text);
    }

    fn key(stroke: Stroke<'_>) -> (Key, Modifiers) {
        match input(stroke) {
            Some(Input::Key { key, modifiers }) => (key, modifiers),
            other => panic!("{other:?}"),
        }
    }

    fn char(text: &str) -> Key {
        let mut scalars = text.chars();
        let (Some(c), None) = (scalars.next(), scalars.next()) else { panic!("{text:?}") };
        Key::Char(c)
    }

    #[test]
    fn typed_text_is_what_the_layout_produced() {
        let stroke = Stroke { key: "a", key_char: Some("A"), shift: true, ..Default::default() };
        assert_eq!(key(stroke).0, char("A"));
        let stroke = Stroke { key: "space", key_char: Some(" "), ..Default::default() };
        assert_eq!(key(stroke).0, char(" "));
    }

    #[test]
    fn a_control_chord_is_the_base_letter() {
        let stroke =
            Stroke { key: "c", key_char: Some("\u{3}"), control: true, ..Default::default() };
        let (press, modifiers) = key(stroke);
        assert_eq!(press, char("c"));
        assert!(modifiers.control);
    }

    #[test]
    fn option_is_meta() {
        let stroke = Stroke { key: "b", key_char: Some("∫"), alt: true, ..Default::default() };
        let (press, modifiers) = key(stroke);
        assert_eq!(press, char("b"));
        assert!(modifiers.alt);
    }

    #[test]
    fn named_keys_keep_their_modifiers() {
        let stroke = Stroke { key: "left", shift: true, ..Default::default() };
        assert_eq!(key(stroke), (Key::Left, Modifiers { shift: true, ..Default::default() }));
        assert_eq!(key(Stroke { key: "f12", ..Default::default() }).0, Key::Function(12));
        assert_eq!(key(Stroke { key: "enter", ..Default::default() }).0, Key::Enter);
    }

    #[test]
    fn command_belongs_to_the_application() {
        assert!(
            input(Stroke { key: "c", key_char: Some("c"), platform: true, ..Default::default() })
                .is_none()
        );
    }

    #[test]
    fn a_nameless_key_without_text_is_dropped() {
        assert!(input(Stroke { key: "f99", ..Default::default() }).is_none());
        assert!(input(Stroke { key: "capslock", ..Default::default() }).is_none());
    }

    #[test]
    fn composed_text_longer_than_a_character_passes() {
        let stroke = Stroke { key: "e", key_char: Some("é"), ..Default::default() };
        assert_eq!(key(stroke).0, char("é"));
        // A grapheme of several scalars is the text itself, not a key.
        let stroke = Stroke { key: "1", key_char: Some("👍🏽"), ..Default::default() };
        assert_eq!(input(stroke), Some(Input::Text("👍🏽".into())));
    }
}
