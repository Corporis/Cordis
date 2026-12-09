//! Where a menu's rows fall and how wide it is, measured as AppKit measures
//! an `NSMenu` (macOS 27): sized to its longest row, with a check column only
//! when a row is checked, and a submenu cascading beside the row that opens it.
use cordis_desktop_core::tab_menu::Entry;
use cordis_ui::{Chrome, Rect};

/// A row's title and the shortcut after its tab, if any.
pub(super) fn split(title: &str) -> (&str, Option<&str>) {
    match title.split_once('\t') {
        Some((label, shortcut)) => (label, Some(shortcut)),
        None => (title, None),
    }
}

/// Whether the menu draws a check column: only when a row in it is checked.
pub(super) fn has_checks(entries: &[Entry]) -> bool {
    entries.iter().any(|entry| matches!(entry, Entry::Item { checked: true, .. }))
}

fn has_submenus(entries: &[Entry]) -> bool {
    entries.iter().any(|entry| matches!(entry, Entry::Submenu { .. }))
}

/// How tall one entry draws.
pub(super) fn entry_height(entry: &Entry) -> f32 {
    if matches!(entry, Entry::Separator) { Chrome::MENU_SEPARATOR } else { Chrome::MENU_ROW }
}

/// The whole menu's height: its rows between the padding over and under them.
pub(super) fn height(entries: &[Entry]) -> f32 {
    Chrome::MENU_PADDING * 2.0 + entries.iter().map(entry_height).sum::<f32>()
}

/// Where row `index` starts, from the menu's top edge.
pub(super) fn row_top(entries: &[Entry], index: usize) -> f32 {
    Chrome::MENU_PADDING + entries.iter().take(index).map(entry_height).sum::<f32>()
}

/// The menu's width: its longest title, then its longest shortcut, its
/// check column and its submenu arrows where it has them. `measure` is a
/// title's width in the menu's type.
pub(super) fn width(entries: &[Entry], measure: &dyn Fn(&str) -> f32) -> f32 {
    let titles = entries.iter().filter_map(|entry| match entry {
        Entry::Item { title, .. } | Entry::Submenu { title, .. } => Some(split(title)),
        Entry::Separator => None,
    });
    let (mut label, mut shortcut) = (0.0_f32, 0.0_f32);
    for (title, keys) in titles {
        label = label.max(measure(title));
        shortcut = shortcut.max(keys.map_or(0.0, measure));
    }
    let shortcut = if shortcut > 0.0 { Chrome::MENU_SHORTCUT_GAP + shortcut } else { 0.0 };
    let check = if has_checks(entries) { Chrome::MENU_CHECK } else { 0.0 };
    let arrow = if has_submenus(entries) { Chrome::MENU_SUBMENU } else { 0.0 };
    (Chrome::MENU_TEXT_INSET + check + label + shortcut + arrow + Chrome::MENU_TRAILING_INSET)
        .ceil()
}

/// Where a submenu `size` opens beside its parent `menu`, whose row starts
/// `row` points down it: to the right, its first row level with that row,
/// unless that runs off `screen`; then to the left. Kept on `screen`.
pub(super) fn cascade(menu: Rect, row: f32, size: (f32, f32), screen: Rect) -> (f32, f32) {
    let (width, height) = size;
    let right = menu.x + menu.width - Chrome::MENU_CASCADE_OVERLAP;
    let left = menu.x - width + Chrome::MENU_CASCADE_OVERLAP;
    let x = if right + width <= screen.x + screen.width || left < screen.x { right } else { left };
    let y = menu.y + row - Chrome::MENU_PADDING;
    let x = x.clamp(screen.x, (screen.x + screen.width - width).max(screen.x));
    let y = y.clamp(screen.y, (screen.y + screen.height - height).max(screen.y));
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, checked: bool) -> Entry {
        Entry::Item { title: title.into(), enabled: true, checked, choice: 0 }
    }

    /// Every character an `A`'s width: AppKit's `A` at 13 points is 8.68.
    fn measure(text: &str) -> f32 {
        text.chars().count() as f32 * 8.68
    }

    #[test]
    fn a_menu_is_as_wide_as_its_longest_title_and_no_wider() {
        // NSMenu: ["A"] is 41 wide (rounded up here, so a title is never
        // cut short), ["A", "A"] 58 tall, ["A", "-", "A"] 69.
        assert_eq!(width(&[item("A", false)], &measure), 42.0);
        assert_eq!(height(&[item("A", false), item("A", false)]), 58.0);
        assert_eq!(height(&[item("A", false), Entry::Separator, item("A", false)]), 69.0);
        let long = width(&[item("A", false), item("AAAA", false)], &measure);
        assert_eq!(long, (33.0 + 4.0 * 8.68_f32).ceil());
    }

    #[test]
    fn a_check_column_is_there_only_when_a_row_is_checked() {
        let plain = [item("A", false), item("B", false)];
        let checked = [item("A", true), item("B", false)];
        assert!(!has_checks(&plain));
        assert!(has_checks(&checked));
        assert_eq!(width(&checked, &measure) - width(&plain, &measure), Chrome::MENU_CHECK);
    }

    #[test]
    fn shortcuts_and_submenus_widen_the_menu_by_their_columns() {
        let plain = width(&[item("Copy", false)], &measure);
        let keyed = width(&[item("Copy\t⌘C", false)], &measure);
        let column = Chrome::MENU_SHORTCUT_GAP + measure("⌘C");
        assert!((keyed - plain - column).abs() <= 1.0, "{keyed} - {plain} is about {column}");
        let nested = [Entry::Submenu { title: "Copy".into(), entries: vec![item("A", false)] }];
        assert_eq!(width(&nested, &measure) - plain, Chrome::MENU_SUBMENU);
        assert_eq!(split("Copy\t⌘C"), ("Copy", Some("⌘C")));
        assert_eq!(split("Copy"), ("Copy", None));
    }

    #[test]
    fn rows_fall_below_the_padding_and_separators() {
        let entries = [item("A", false), Entry::Separator, item("B", false)];
        assert_eq!(row_top(&entries, 0), Chrome::MENU_PADDING);
        assert_eq!(row_top(&entries, 2), Chrome::MENU_PADDING + 24.0 + 11.0);
    }

    #[test]
    fn a_submenu_opens_to_the_right_unless_the_screen_ends_there() {
        let screen = Rect { x: 0.0, y: 0.0, width: 1000.0, height: 800.0 };
        let menu = Rect { x: 100.0, y: 100.0, width: 150.0, height: 200.0 };
        let (x, y) = cascade(menu, 29.0, (120.0, 100.0), screen);
        assert_eq!(x, 250.0 - Chrome::MENU_CASCADE_OVERLAP);
        assert_eq!(y, 100.0 + 29.0 - Chrome::MENU_PADDING);
        let edge = Rect { x: 820.0, ..menu };
        let (x, _) = cascade(edge, 29.0, (120.0, 100.0), screen);
        assert_eq!(x, 820.0 - 120.0 + Chrome::MENU_CASCADE_OVERLAP);
        let low = Rect { y: 760.0, ..menu };
        let (_, y) = cascade(low, 29.0, (120.0, 100.0), screen);
        assert_eq!(y, 700.0);
    }
}
