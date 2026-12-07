//! Moving a highlight through a list with the keyboard, as the Mac
//! pickers do (`PickerSelection`, `onPickerNavigation`): the arrows, Home,
//! End and the page keys, and Emacs' ⌃P, ⌃N, ⌃V, ⌥V, ⌥< and ⌥>. ⌃B and ⌃F
//! stay with the search field.

use gpui::Keystroke;

/// Rows a page key moves (`pageSize`).
const PAGE: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Movement {
    Previous,
    Next,
    PageUp,
    PageDown,
    First,
    Last,
}

/// The movement `keystroke` asks for, or `None` for a key the list leaves alone.
pub fn movement(keystroke: &Keystroke) -> Option<Movement> {
    let m = keystroke.modifiers;
    if m.platform || m.function {
        return None;
    }
    let key = keystroke.key.as_str();
    match (m.control, m.alt, m.shift) {
        (false, false, false) => match key {
            "up" => Some(Movement::Previous),
            "down" => Some(Movement::Next),
            "home" => Some(Movement::First),
            "end" => Some(Movement::Last),
            "pageup" => Some(Movement::PageUp),
            "pagedown" => Some(Movement::PageDown),
            _ => None,
        },
        (true, false, false) => match key {
            "p" => Some(Movement::Previous),
            "n" => Some(Movement::Next),
            "v" => Some(Movement::PageDown),
            _ => None,
        },
        // ⌥< and ⌥> are shifted: a layout reports the character or the key.
        (false, true, shift) => match (key, shift) {
            ("v", false) => Some(Movement::PageUp),
            ("<", _) | (",", true) => Some(Movement::First),
            (">", _) | (".", true) => Some(Movement::Last),
            _ => None,
        },
        _ => None,
    }
}

/// Where the highlight goes among `available`, from `current`. A highlight
/// that is not there starts from the end the movement comes from.
pub fn navigate(current: Option<usize>, movement: Movement, available: &[usize]) -> Option<usize> {
    navigate_with_page_size(current, movement, available, PAGE)
}

/// Moves through a list whose visible row count depends on the window size.
pub fn navigate_with_page_size(
    current: Option<usize>,
    movement: Movement,
    available: &[usize],
    page_size: usize,
) -> Option<usize> {
    let (first, last) = (available.first().copied()?, available.last().copied()?);
    let page = page_size.clamp(1, available.len()) as isize;
    let step: isize = match movement {
        Movement::First => return Some(first),
        Movement::Last => return Some(last),
        Movement::Previous => -1,
        Movement::Next => 1,
        Movement::PageUp => -page,
        Movement::PageDown => page,
    };
    let Some(at) = current.and_then(|id| available.iter().position(|other| *other == id)) else {
        return Some(if step > 0 { first } else { last });
    };
    let to = at.saturating_add_signed(step).min(available.len() - 1);
    Some(available[to])
}

/// The highlight kept when it is still listed, else the first row.
pub fn reconcile(current: Option<usize>, available: &[usize]) -> Option<usize> {
    current.filter(|id| available.contains(id)).or_else(|| available.first().copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &'static str) -> Option<Movement> {
        movement(&Keystroke::parse(text).expect("keystroke"))
    }

    #[test]
    fn arrows_and_emacs_keys_move_and_others_do_not() {
        assert_eq!(key("up"), Some(Movement::Previous));
        assert_eq!(key("ctrl-n"), Some(Movement::Next));
        assert_eq!(key("ctrl-v"), Some(Movement::PageDown));
        assert_eq!(key("alt-v"), Some(Movement::PageUp));
        assert_eq!(key("end"), Some(Movement::Last));
        for text in ["ctrl-b", "ctrl-f", "cmd-up", "a", "enter"] {
            assert_eq!(key(text), None, "{text}");
        }
    }

    #[test]
    fn the_highlight_stays_in_the_list_and_stops_at_its_ends() {
        let rows = [2, 5, 7];
        assert_eq!(navigate(Some(5), Movement::Next, &rows), Some(7));
        assert_eq!(navigate(Some(7), Movement::Next, &rows), Some(7));
        assert_eq!(navigate(Some(5), Movement::PageUp, &rows), Some(2));
        assert_eq!(navigate(None, Movement::Previous, &rows), Some(7));
        assert_eq!(navigate(Some(9), Movement::Next, &rows), Some(2));
        assert_eq!(navigate(Some(5), Movement::First, &[]), None);
        assert_eq!(reconcile(Some(9), &rows), Some(2));
        assert_eq!(reconcile(Some(7), &rows), Some(7));
    }
}
