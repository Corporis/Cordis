//! A key as GPUI names it, to what the terminal is sent.
//!
//! The rules are the Mac app's (`KeyCaptureMac.input(for:)`): a control
//! chord is built from the base letter, Option is Meta, and Command is the
//! application's. The engine encodes the result against the far side's modes.

use tether_ffi::{KeyModifiers, KeyPress, TerminalInput};
use tether_plugin::Chord;

pub type KeyBindings = std::collections::BTreeMap<String, [Option<KeyBinding>; 2]>;

/// Reads only the selected identity library's local SwiftUI preferences.
pub fn legacy_bindings(synced: Option<&[u8]>, legacy: Option<&[u8]>, scope: &str) -> KeyBindings {
    if let Some(archive) =
        synced.and_then(|data| serde_json::from_slice::<serde_json::Value>(data).ok())
        && let Some(accounts) = archive["accounts"].as_object()
    {
        return accounts
            .get(scope)
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(id, entry)| {
                Some((id.clone(), binding_slots(&entry["change"]["bindings"])?))
            })
            .collect();
    }
    if scope != "local" {
        return KeyBindings::new();
    }
    legacy
        .and_then(|data| serde_json::from_slice::<serde_json::Value>(data).ok())
        .as_ref()
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(id, slots)| Some((id.clone(), binding_slots(slots)?)))
        .collect()
}

pub fn binding_slots(value: &serde_json::Value) -> Option<[Option<KeyBinding>; 2]> {
    let slots: [Option<KeyBinding>; 2] = serde_json::from_value(value.clone()).ok()?;
    let slots = slots.map(|slot| slot.map(|key| KeyBinding::new(&key.key, key.modifiers)));
    if slots.iter().flatten().any(|key| !key.valid())
        || (slots[0].is_some() && slots[0] == slots[1])
    {
        return None;
    }
    Some(slots)
}

#[cfg(test)]
mod legacy_tests {
    use super::*;

    #[test]
    fn swift_shortcuts_migrate_only_for_the_current_account() {
        let archive = br#"{"accounts":{"account-a":{
            "restoreTab":{"change":{"bindings":[{"key":"return","modifiers":8},null]}},
            "newTab":{"change":{"bindings":[null,null]}},
            "nextTab":{"change":{}}
        }}}"#;
        let legacy = br#"{"newTab":[{"key":"n","modifiers":8},null]}"#;
        assert!(legacy_bindings(Some(archive), Some(legacy), "local").is_empty());
        let bindings = legacy_bindings(Some(archive), Some(legacy), "account-a");
        assert_eq!(bindings["restoreTab"], [KeyBinding::parse("Cmd+enter"), None]);
        assert_eq!(bindings["newTab"], [None, None]);
        assert!(!bindings.contains_key("nextTab"));
        assert_eq!(
            legacy_bindings(None, Some(legacy), "local")["newTab"],
            [KeyBinding::parse("Cmd+n"), None]
        );
    }
}

/// The parts of a keystroke the mapping reads. `key` is GPUI's name for the
/// key without modifiers; `key_char` is the text the layout produced with them.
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

/// Whether `chord` is this key. `|` is the shifted backslash a window may report.
pub fn chord_hit(key: &str, shift: bool, alt: bool, command: bool, chord: &Chord) -> bool {
    let (key, shift) = if key == "|" { ("\\", true) } else { (key, shift) };
    chord.key == key && chord.shift == shift && chord.alt == alt && chord.command == command
}

/// `None` is a key the terminal does not take: an application shortcut, or
/// a key with no text and no name.
pub fn input(stroke: Stroke<'_>) -> Option<TerminalInput> {
    if stroke.platform {
        return None;
    }
    let modifiers = KeyModifiers { shift: stroke.shift, alt: stroke.alt, control: stroke.control };
    let key = match named(stroke.key) {
        Some(key) => key,
        None => KeyPress::Char { text: text(stroke)? },
    };
    Some(TerminalInput::Key { key, modifiers })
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

fn named(key: &str) -> Option<KeyPress> {
    Some(match key {
        "enter" => KeyPress::Enter,
        "tab" => KeyPress::Tab,
        "backspace" => KeyPress::Backspace,
        "escape" => KeyPress::Escape,
        "delete" => KeyPress::Delete,
        "insert" => KeyPress::Insert,
        "up" => KeyPress::Up,
        "down" => KeyPress::Down,
        "left" => KeyPress::Left,
        "right" => KeyPress::Right,
        "home" => KeyPress::Home,
        "end" => KeyPress::End,
        "pageup" => KeyPress::PageUp,
        "pagedown" => KeyPress::PageDown,
        _ => {
            let number: u8 = key.strip_prefix('f')?.parse().ok()?;
            if !(1..=20).contains(&number) {
                return None;
            }
            KeyPress::Function { number }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_is_the_shifted_backslash() {
        let split = Chord { key: "\\".into(), shift: true, alt: false, command: true };
        assert!(chord_hit("|", false, false, true, &split));
        assert!(chord_hit("\\", true, false, true, &split));
        assert!(!chord_hit("\\", false, false, true, &split));
        let across = Chord { key: "\\".into(), shift: false, alt: false, command: true };
        assert!(chord_hit("\\", false, false, true, &across));
        assert!(!chord_hit("|", false, false, true, &across));
    }

    fn key(stroke: Stroke<'_>) -> (KeyPress, KeyModifiers) {
        match input(stroke) {
            Some(TerminalInput::Key { key, modifiers }) => (key, modifiers),
            other => panic!("{other:?}"),
        }
    }

    fn char(text: &str) -> KeyPress {
        KeyPress::Char { text: text.to_owned() }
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
        assert_eq!(
            key(stroke),
            (KeyPress::Left, KeyModifiers { shift: true, ..Default::default() })
        );
        assert_eq!(
            key(Stroke { key: "f12", ..Default::default() }).0,
            KeyPress::Function { number: 12 }
        );
        assert_eq!(key(Stroke { key: "enter", ..Default::default() }).0, KeyPress::Enter);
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
        let stroke = Stroke { key: "1", key_char: Some("👍🏽"), ..Default::default() };
        assert_eq!(key(stroke).0, char("👍🏽"));
    }
}
/// A logical shortcut stored independently of GPUI's window key map.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize)]
pub struct KeyBinding {
    pub key: String,
    pub modifiers: u8,
}

impl KeyBinding {
    pub const CONTROL: u8 = 1;
    pub const ALT: u8 = 2;
    pub const SHIFT: u8 = 4;
    pub const COMMAND: u8 = 8;

    pub fn new(key: &str, modifiers: u8) -> Self {
        let key = match (modifiers & Self::SHIFT != 0, key) {
            (true, "{") => "[",
            (true, "}") => "]",
            (true, "|") => "\\",
            (_, "return") => "enter",
            (_, "+") => "plus",
            _ => key,
        };
        Self { key: key.to_lowercase(), modifiers }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('+').peekable();
        let mut modifiers = 0;
        while let Some(part) = parts.next() {
            let part = part.trim().to_lowercase();
            if parts.peek().is_none() {
                let chord = Self::new(&part, modifiers);
                return chord.valid().then_some(chord);
            }
            let modifier = match part.as_str() {
                "ctrl" | "control" => Self::CONTROL,
                "alt" | "option" => Self::ALT,
                "shift" => Self::SHIFT,
                "cmd" | "command" => Self::COMMAND,
                _ => return None,
            };
            if modifiers & modifier != 0 {
                return None;
            }
            modifiers |= modifier;
        }
        None
    }

    pub fn valid(&self) -> bool {
        let function = self
            .key
            .strip_prefix('f')
            .and_then(|key| key.parse::<u8>().ok())
            .is_some_and(|n| (1..=20).contains(&n) && self.key == format!("f{n}"));
        let named = matches!(
            self.key.as_str(),
            "left"
                | "right"
                | "up"
                | "down"
                | "enter"
                | "tab"
                | "space"
                | "escape"
                | "backspace"
                | "delete"
                | "home"
                | "end"
                | "pageup"
                | "pagedown"
                | "plus"
        );
        let character = self.key.chars().count() == 1
            && self.key.chars().all(|c| !c.is_control() && !c.is_whitespace() && c != '+');
        self.modifiers <= 15
            && self.key == self.key.to_lowercase()
            && (function
                || (self.modifiers & (Self::COMMAND | Self::ALT | Self::CONTROL) != 0
                    && (named || character)))
    }

    /// The chord as the platform writes it in a menu: `⇧⌘T` on a Mac,
    /// `Ctrl+Shift+T` elsewhere. [`Self::label`] is the stored form.
    pub fn symbols(&self) -> String {
        let key = match self.key.as_str() {
            "left" => "←".to_owned(),
            "right" => "→".to_owned(),
            "up" => "↑".to_owned(),
            "down" => "↓".to_owned(),
            "enter" => "↩".to_owned(),
            "tab" => "⇥".to_owned(),
            "space" => "Space".to_owned(),
            "escape" => "⎋".to_owned(),
            "backspace" => "⌫".to_owned(),
            "delete" => "⌦".to_owned(),
            "home" => "↖".to_owned(),
            "end" => "↘".to_owned(),
            "pageup" => "⇞".to_owned(),
            "pagedown" => "⇟".to_owned(),
            "plus" => "+".to_owned(),
            other => other.to_uppercase(),
        };
        if cfg!(target_os = "macos") {
            let marks =
                [(Self::CONTROL, "⌃"), (Self::ALT, "⌥"), (Self::SHIFT, "⇧"), (Self::COMMAND, "⌘")];
            let mut text: String = marks
                .iter()
                .filter_map(|&(bit, mark)| (self.modifiers & bit != 0).then_some(mark))
                .collect();
            text.push_str(&key);
            text
        } else {
            let names = [
                (Self::CONTROL, "Ctrl"),
                (Self::ALT, "Alt"),
                (Self::SHIFT, "Shift"),
                (Self::COMMAND, "Win"),
            ];
            let mut parts: Vec<&str> = names
                .iter()
                .filter_map(|&(bit, name)| (self.modifiers & bit != 0).then_some(name))
                .collect();
            parts.push(&key);
            parts.join("+")
        }
    }

    pub fn label(&self) -> String {
        let parts = [
            (Self::CONTROL, "Ctrl"),
            (Self::ALT, "Alt"),
            (Self::SHIFT, "Shift"),
            (Self::COMMAND, "Cmd"),
        ];
        let mut labels: Vec<_> = parts
            .iter()
            .filter_map(|&(bit, name)| (self.modifiers & bit != 0).then_some(name))
            .collect();
        labels.push(&self.key);
        labels.join("+")
    }
}

#[cfg(test)]
mod symbols {
    use super::KeyBinding;

    #[test]
    fn a_chord_is_written_as_the_platform_writes_it() {
        let chord = |text: &str| KeyBinding::parse(text).expect("a chord").symbols();
        if cfg!(target_os = "macos") {
            assert_eq!(chord("Cmd+Shift+t"), "⇧⌘T");
            assert_eq!(chord("Ctrl+`"), "⌃`");
            assert_eq!(chord("Cmd+left"), "⌘←");
            assert_eq!(chord("Alt+Cmd+enter"), "⌥⌘↩");
        } else {
            assert_eq!(chord("Cmd+Shift+t"), "Shift+Win+T");
            assert_eq!(chord("Ctrl+`"), "Ctrl+`");
        }
        assert_eq!(chord("f5"), "F5");
    }
}
