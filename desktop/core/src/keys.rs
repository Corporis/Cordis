//! The window's own key bindings, stored apart from GPUI's key map. What a
//! key sends to the terminal is `tether_view::keys`.

use tether_plugin::Chord;

pub type KeyBindings = std::collections::BTreeMap<String, [Option<KeyBinding>; 2]>;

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

/// Whether `chord` is this key. `|` is the shifted backslash a window may report.
pub fn chord_hit(key: &str, shift: bool, alt: bool, command: bool, chord: &Chord) -> bool {
    let (key, shift) = if key == "|" { ("\\", true) } else { (key, shift) };
    chord.key == key && chord.shift == shift && chord.alt == alt && chord.command == command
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
