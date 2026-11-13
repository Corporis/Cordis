//! The pages that show this app's own settings: General, Appearance and
//! History.

use tether_desktop::quick::Preferences;
use tether_desktop::settings::Section;
use tether_ui::{Group, Page, Row, Tone};

pub(in crate::settings_window) fn history_limit_label(lines: Option<u64>) -> String {
    lines.map_or_else(|| "Unlimited".into(), |lines| format!("{lines} lines"))
}

pub(in crate::settings_window) fn history_page(
    lines: Option<u64>,
    problem: Option<String>,
) -> Page {
    let mut rows = vec![Row::Picker {
        id: "history-lines".into(),
        label: "Lines per Session".into(),
        value: history_limit_label(lines),
    }];
    rows.push(Row::Note {
        text: "Applies when a terminal opens. Reopen Closed Tab restores a saved session.".into(),
        tone: Tone::Secondary,
    });
    if let Some(problem) = problem {
        rows.push(Row::Note { text: problem, tone: Tone::Warning });
    }
    Page {
        key: "history".into(),
        title: Section::History.title().into(),
        subtitle: Section::History.subtitle().into(),
        groups: vec![Group { header: None, rows }],
        ..Page::default()
    }
}

pub(super) fn appearance_page() -> Page {
    let section = Section::Appearance;
    let prefs = Preferences::load();
    Page {
        key: "Appearance".into(),
        title: section.title().into(),
        subtitle: section.subtitle().into(),
        groups: vec![
            Group { header: Some("Window".into()), rows: appearance_window_rows(&prefs) },
            Group { header: Some("Terminal".into()), rows: appearance_terminal_rows(&prefs) },
        ],
        ..Page::default()
    }
}

fn appearance_picker(id: &str, label: &str, value: String) -> Row {
    Row::Picker { id: id.into(), label: label.into(), value }
}

/// Appearance, Theme, the glass's opacity while it is Frosted Glass, and
/// the tab layout.
fn appearance_window_rows(prefs: &Preferences) -> Vec<Row> {
    use tether_desktop::appearance::Theme;
    use tether_desktop::appearance_menu::{OPACITY, SCHEME, TAB_LAYOUT, THEME, percent_label};
    let terminal = prefs.terminal;
    let mut rows = vec![
        appearance_picker(SCHEME, "Appearance", terminal.scheme.label().into()),
        appearance_picker(THEME, "Theme", terminal.theme.label().into()),
    ];
    if terminal.theme == Theme::Frosted {
        if crate::platform::opaque_required() {
            rows.push(Row::Note {
                text: "System accessibility settings require an opaque background.".into(),
                tone: Tone::Secondary,
            });
        } else {
            let opacity = percent_label(terminal.opacity);
            rows.push(appearance_picker(OPACITY, "Background Opacity", opacity));
        }
    }
    let layout = if terminal.vertical_tabs { "Vertical" } else { "Horizontal" };
    rows.push(appearance_picker(TAB_LAYOUT, "Tab Layout", layout.into()));
    rows
}

/// Size, padding, and the faces the grid is drawn in.
fn appearance_terminal_rows(prefs: &Preferences) -> Vec<Row> {
    use tether_desktop::appearance_menu::{
        FACE, FONT_SIZE, IMPORT_FONT, PADDING, WIDE_FACE, face_label, points,
    };
    let faces = crate::pane::font_faces();
    vec![
        appearance_picker(FONT_SIZE, "Font Size", points(prefs.terminal.font_points)),
        appearance_picker(PADDING, "Padding", points(prefs.terminal.padding)),
        appearance_picker(FACE, "Terminal Font", face_label(&prefs.fonts.primary, &faces)),
        appearance_picker(WIDE_FACE, "Wide Character Font", face_label(&prefs.fonts.wide, &faces)),
        Row::Button { id: IMPORT_FONT.into(), title: "Import Font".into(), destructive: false },
    ]
}

/// `unregistered` names the quick terminal's chords the system refused —
/// ones another app owns — and is empty when there are none.
pub(in crate::settings_window) fn general_page(shortcut: &str, unregistered: &str) -> Page {
    let prefs = tether_desktop::quick::Preferences::load();
    let mut page = general_rows(shortcut, &prefs);
    if !unregistered.is_empty() {
        let at = page.groups[QUICK_GROUP]
            .rows
            .iter()
            .position(|row| matches!(row, Row::Value { .. }))
            .map_or(0, |row| row + 1);
        page.groups[QUICK_GROUP].rows.insert(
            at,
            Row::Note { text: format!("Not registered: {unregistered}"), tone: Tone::Warning },
        );
    }
    page
}

/// Where `general_rows` puts the quick terminal.
const QUICK_GROUP: usize = 1;

fn general_rows(shortcut: &str, prefs: &Preferences) -> Page {
    Page {
        key: "General".into(),
        title: Section::General.title().into(),
        subtitle: Section::General.subtitle().into(),
        groups: vec![
            Group {
                header: Some("On Launch".into()),
                rows: vec![Row::Toggle {
                    id: "open-local".into(),
                    label: "Open Local Terminal".into(),
                    symbol: None,
                    on: prefs.open_local,
                    help: None,
                }],
            },
            quick_group(shortcut, prefs),
            Group {
                header: Some("Window".into()),
                rows: vec![Row::Toggle {
                    id: "always-on-top".into(),
                    label: "Keep Window on Top".into(),
                    symbol: None,
                    on: prefs.always_on_top,
                    help: None,
                }],
            },
            Group {
                header: Some("When the Window Closes".into()),
                rows: vec![Row::Picker {
                    id: "close-window".into(),
                    label: "Close Button".into(),
                    value: prefs.close.label().into(),
                }],
            },
            Group {
                header: Some("When the Last Tab Closes".into()),
                rows: vec![Row::Picker {
                    id: "last-tab".into(),
                    label: "After the Last Tab".into(),
                    value: last_tab_label(prefs.quit_after_last_tab).into(),
                }],
            },
        ],
        ..Page::default()
    }
}

fn quick_group(shortcut: &str, prefs: &Preferences) -> Group {
    Group {
        header: Some("Quick Terminal".into()),
        rows: vec![
            Row::Toggle {
                id: "quick-enabled".into(),
                label: "Enable Quick Terminal".into(),
                symbol: None,
                on: prefs.enabled,
                help: None,
            },
            Row::Value {
                label: "Global Shortcut".into(),
                value: if shortcut.is_empty() { "Unassigned".into() } else { shortcut.into() },
            },
            Row::Button {
                id: "quick-change".into(),
                title: "Change Shortcut…".into(),
                destructive: false,
            },
            Row::Toggle {
                id: "quick-autohide".into(),
                label: "Hide When Switching Apps".into(),
                symbol: None,
                on: prefs.auto_hide,
                help: None,
            },
            Row::Toggle {
                id: "quick-menubar".into(),
                label: "Show in Menu Bar".into(),
                symbol: None,
                on: prefs.menu_bar,
                help: None,
            },
            Row::Button {
                id: "quick-toggle".into(),
                title: "Show / Hide Quick Terminal".into(),
                destructive: false,
            },
            Row::Button {
                id: "quick-reset".into(),
                title: "Reset Size".into(),
                destructive: false,
            },
        ],
    }
}

/// `LastTabPreference`, as the picker names each.
pub(in crate::settings_window) fn last_tab_label(quit: bool) -> &'static str {
    if quit { "Quit" } else { "No Open Terminals" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quick_terminal_can_be_shown_and_its_shortcut_changed_from_general() {
        let page = general_rows("Ctrl+`", &Preferences::default());
        let quick: Vec<_> = page.groups[QUICK_GROUP]
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Button { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(quick, ["quick-change", "quick-toggle", "quick-reset"]);
        let last = page.groups.last().unwrap();
        assert_eq!(last.header.as_deref(), Some("When the Last Tab Closes"));
        assert!(matches!(&last.rows[0], Row::Picker { value, .. } if value == "No Open Terminals"));
    }

    #[test]
    fn quitting_after_the_last_tab_is_kept_where_the_mac_keeps_it() {
        let quit = Preferences { quit_after_last_tab: true, ..Preferences::default() };
        assert!(quit.to_json().contains(r#""closeLastTab":"quit""#));
        assert!(Preferences::parse(&quit.to_json()).quit_after_last_tab);
        assert!(!Preferences::parse(&Preferences::default().to_json()).quit_after_last_tab);
        assert!(!Preferences::parse("{}").quit_after_last_tab);
        assert_eq!(last_tab_label(true), "Quit");
    }
}
