//! Settings ▸ Appearance's pickers: what each one lists, which entry is
//! ticked, and what choosing one changes. The window shows the menu.

use crate::appearance::{self, SYSTEM_FONT, Scheme, Theme};
use crate::quick::Preferences;

/// The row ids the Appearance page uses.
pub const SCHEME: &str = "appearance-scheme";
pub const THEME: &str = "appearance-theme";
pub const OPACITY: &str = "appearance-opacity";
pub const TAB_LAYOUT: &str = "tab-layout";
pub const FONT_SIZE: &str = "terminal-font";
pub const PADDING: &str = "terminal-padding";
pub const FACE: &str = "terminal-face";
pub const WIDE_FACE: &str = "terminal-wide-face";
pub const IMPORT_FONT: &str = "terminal-import-font";

/// One face in the renderer's catalogue: its id and what it is called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Scheme(Scheme),
    Theme(Theme),
    Opacity(u8),
    Vertical(bool),
    FontSize(u8),
    Padding(u8),
    Face(String),
    WideFace(String),
}

/// An entry of a picker's menu: its title, what it chooses, and whether
/// it is what is chosen now.
pub type Entry = (String, Choice, bool);

/// The menu behind `id`, or `None` when `id` is not one of these pickers.
/// The font sizes Appearance offers, in points.
const FONT_POINTS: std::ops::RangeInclusive<u8> = 10..=24;

/// `current` a point bigger or smaller, within what Appearance offers, or
/// the default size for `None`.
pub fn stepped_font_points(current: u8, step: Option<i8>) -> u8 {
    let Some(step) = step else { return crate::quick::TerminalAppearance::default().font_points };
    let next = i16::from(current) + i16::from(step);
    u8::try_from(next.clamp(i16::from(*FONT_POINTS.start()), i16::from(*FONT_POINTS.end())))
        .unwrap_or(current)
}

pub fn entries(id: &str, prefs: &Preferences, faces: &[Face]) -> Option<Vec<Entry>> {
    let terminal = prefs.terminal;
    let entries = match id {
        SCHEME => Scheme::ALL
            .map(|scheme| {
                (scheme.label().into(), Choice::Scheme(scheme), scheme == terminal.scheme)
            })
            .to_vec(),
        THEME => Theme::ALL
            .map(|theme| (theme.label().into(), Choice::Theme(theme), theme == terminal.theme))
            .to_vec(),
        OPACITY => (appearance::MIN_OPACITY..=appearance::MAX_OPACITY)
            .step_by(5)
            .map(|percent| {
                (percent_label(percent), Choice::Opacity(percent), percent == terminal.opacity)
            })
            .collect(),
        TAB_LAYOUT => [("Horizontal", false), ("Vertical", true)]
            .map(|(name, vertical)| {
                (name.into(), Choice::Vertical(vertical), vertical == terminal.vertical_tabs)
            })
            .to_vec(),
        FONT_SIZE => FONT_POINTS
            .map(|size| (points(size), Choice::FontSize(size), size == terminal.font_points))
            .collect(),
        PADDING => (0..=40)
            .step_by(2)
            .map(|size| (points(size), Choice::Padding(size), size == terminal.padding))
            .collect(),
        FACE => face_entries(&prefs.fonts.primary, faces, Choice::Face),
        WIDE_FACE => face_entries(&prefs.fonts.wide, faces, Choice::WideFace),
        _ => return None,
    };
    Some(entries)
}

/// "System Default", the chosen face when the catalogue no longer has it,
/// then every face in the catalogue.
fn face_entries(chosen: &str, faces: &[Face], choice: fn(String) -> Choice) -> Vec<Entry> {
    let system =
        (face_label(SYSTEM_FONT, faces), choice(SYSTEM_FONT.into()), chosen == SYSTEM_FONT);
    let missing = (chosen != SYSTEM_FONT && !faces.iter().any(|face| face.id == chosen))
        .then(|| (chosen.to_owned(), choice(chosen.to_owned()), true));
    let listed = faces
        .iter()
        .filter(|face| face.id != SYSTEM_FONT)
        .map(|face| (face.name.clone(), choice(face.id.clone()), face.id == chosen));
    std::iter::once(system).chain(missing).chain(listed).collect()
}

/// What choosing `choice` changes.
pub fn apply(choice: Choice, prefs: &mut Preferences) {
    let terminal = &mut prefs.terminal;
    match choice {
        Choice::Scheme(scheme) => terminal.scheme = scheme,
        Choice::Theme(theme) => terminal.theme = theme,
        Choice::Opacity(percent) => terminal.opacity = appearance::clamp_opacity(percent.into()),
        Choice::Vertical(vertical) => terminal.vertical_tabs = vertical,
        Choice::FontSize(size) => terminal.font_points = size,
        Choice::Padding(size) => terminal.padding = size,
        Choice::Face(id) => prefs.fonts.primary = id,
        Choice::WideFace(id) => prefs.fonts.wide = id,
    }
}

/// A face's name on the page: "System Default", or the catalogue's name
/// for it, or the id when the catalogue has none.
pub fn face_label(id: &str, faces: &[Face]) -> String {
    if id == SYSTEM_FONT {
        return "System Default".into();
    }
    faces.iter().find(|face| face.id == id).map_or_else(|| id.to_owned(), |face| face.name.clone())
}

/// The number a stepper's row shows for `id`, as saved — between two of
/// its menu's entries when it was set elsewhere.
pub fn current_number(id: &str, prefs: &Preferences) -> Option<u32> {
    let terminal = prefs.terminal;
    match id {
        OPACITY => Some(terminal.opacity.into()),
        FONT_SIZE => Some(terminal.font_points.into()),
        PADDING => Some(terminal.padding.into()),
        _ => None,
    }
}

pub fn percent_label(percent: u8) -> String {
    format!("{percent}%")
}

pub fn points(size: u8) -> String {
    format!("{size} pt")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn faces() -> Vec<Face> {
        ["Menlo-Regular", "abc:0"]
            .map(|id| Face { id: id.into(), name: format!("{id} name") })
            .to_vec()
    }

    fn ticked(entries: &[Entry]) -> Vec<&str> {
        entries.iter().filter(|entry| entry.2).map(|entry| entry.0.as_str()).collect()
    }

    #[test]
    fn each_picker_ticks_what_is_chosen() {
        let prefs = Preferences::default();
        let menu = |id| entries(id, &prefs, &faces()).unwrap();
        assert_eq!(ticked(&menu(SCHEME)), ["System"]);
        assert_eq!(ticked(&menu(THEME)), ["Classic"]);
        assert_eq!(ticked(&menu(OPACITY)), ["60%"]);
        assert_eq!(menu(OPACITY).len(), 11);
        assert_eq!(ticked(&menu(TAB_LAYOUT)), ["Horizontal"]);
        assert_eq!(ticked(&menu(FONT_SIZE)), ["13 pt"]);
        assert_eq!(ticked(&menu(PADDING)), ["12 pt"]);
        assert_eq!(ticked(&menu(FACE)), ["System Default"]);
        assert_eq!(menu(FACE).len(), 3);
        assert_eq!(entries("history-lines", &prefs, &faces()), None);
    }

    #[test]
    fn a_face_the_catalogue_lost_is_still_listed_as_chosen() {
        let mut prefs = Preferences::default();
        apply(Choice::Face("gone:1".into()), &mut prefs);
        apply(Choice::WideFace("abc:0".into()), &mut prefs);
        let face = entries(FACE, &prefs, &faces()).unwrap();
        assert_eq!(ticked(&face), ["gone:1"]);
        assert_eq!(ticked(&entries(WIDE_FACE, &prefs, &faces()).unwrap()), ["abc:0 name"]);
        assert_eq!(face_label("abc:0", &faces()), "abc:0 name");
        assert_eq!(face_label("gone:1", &faces()), "gone:1");
    }

    #[test]
    fn choosing_changes_only_its_own_preference() {
        let mut prefs = Preferences::default();
        for choice in [
            Choice::Scheme(Scheme::Dark),
            Choice::Theme(Theme::Frosted),
            Choice::Opacity(80),
            Choice::Vertical(true),
            Choice::FontSize(16),
            Choice::Padding(4),
        ] {
            apply(choice, &mut prefs);
        }
        let terminal = prefs.terminal;
        assert_eq!(
            (terminal.scheme, terminal.theme, terminal.opacity),
            (Scheme::Dark, Theme::Frosted, 80)
        );
        assert_eq!((terminal.vertical_tabs, terminal.font_points, terminal.padding), (true, 16, 4));
        assert_eq!(stepped_font_points(13, Some(1)), 14);
        assert_eq!(stepped_font_points(24, Some(1)), 24);
        assert_eq!(stepped_font_points(10, Some(-1)), 10);
        assert_eq!(stepped_font_points(18, None), 13);
        assert_eq!(prefs.fonts, crate::appearance::TerminalFonts::default());
        assert!(prefs.open_local);
    }
}
