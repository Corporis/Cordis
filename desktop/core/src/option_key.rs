//! Settings ▸ General ▸ Option as Meta: which Option keys send ESC and the
//! key, as Ghostty's `macos-option-as-alt` decides it.
//!
//! On a US layout Option types characters nobody needs at a prompt, and is
//! better as Meta. On most others it types ones people do — a German Mac's
//! `@ [ ] { } | \ ~` are all Option chords — and taking it for Meta would
//! leave them no way to type those.

pub const PICKER: &str = "option-as-meta";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OptionKey {
    /// Both on a US-style layout, neither on any other.
    #[default]
    Automatic,
    /// Option types the layout's characters.
    Off,
    Left,
    Right,
    Both,
}

/// The layouts whose Option characters nobody types at a prompt, by their
/// input source ID — the ones Ghostty treats the same way.
const US_STYLE_LAYOUTS: [&str; 2] = ["com.apple.keylayout.US", "com.apple.keylayout.ABC"];

impl OptionKey {
    pub const ALL: [Self; 5] = [Self::Automatic, Self::Off, Self::Left, Self::Right, Self::Both];

    /// What a stored value names; one this build does not know is Automatic.
    pub fn parse(value: &str) -> Self {
        Self::ALL.into_iter().find(|key| key.stored() == value).unwrap_or_default()
    }

    pub fn stored(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Off => "off",
            Self::Left => "left",
            Self::Right => "right",
            Self::Both => "both",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::Off => "Off",
            Self::Left => "Left Option",
            Self::Right => "Right Option",
            Self::Both => "Both Option Keys",
        }
    }

    /// Whether the left and the right Option key are Meta, with `layout`
    /// the keyboard layout's input source ID.
    pub fn meta(self, layout: &str) -> (bool, bool) {
        match self {
            Self::Automatic if US_STYLE_LAYOUTS.contains(&layout) => (true, true),
            Self::Automatic | Self::Off => (false, false),
            Self::Left => (true, false),
            Self::Right => (false, true),
            Self::Both => (true, true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_is_meta_on_a_us_layout_only() {
        assert_eq!(OptionKey::Automatic.meta("com.apple.keylayout.US"), (true, true));
        assert_eq!(OptionKey::Automatic.meta("com.apple.keylayout.ABC"), (true, true));
        assert_eq!(OptionKey::Automatic.meta("com.apple.keylayout.German"), (false, false));
        assert_eq!(OptionKey::Automatic.meta(""), (false, false), "an unknown layout types");
        assert_eq!(OptionKey::Off.meta("com.apple.keylayout.US"), (false, false));
        assert_eq!(OptionKey::Left.meta("com.apple.keylayout.German"), (true, false));
        assert_eq!(OptionKey::Right.meta("com.apple.keylayout.US"), (false, true));
        assert_eq!(OptionKey::Both.meta("com.apple.keylayout.German"), (true, true));
    }

    #[test]
    fn each_choice_is_stored_by_a_name_it_reads_back() {
        for key in OptionKey::ALL {
            assert_eq!(OptionKey::parse(key.stored()), key);
        }
        assert_eq!(OptionKey::parse("sideways"), OptionKey::Automatic);
    }
}
