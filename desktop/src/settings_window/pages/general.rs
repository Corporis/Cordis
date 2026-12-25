//! The pages that show this app's own settings: General, Appearance and
//! History.

use cordis_desktop_core::quick::{CloseWindow, Preferences};
use cordis_desktop_core::settings::Section;
use cordis_ui::{Group, Page, Row, Tone};

/// `10,000 lines`, or Unlimited.
pub(in crate::settings_window) fn history_limit_label(lines: Option<u64>) -> String {
    lines.map_or_else(|| "Unlimited".into(), |lines| format!("{} lines", grouped(lines)))
}

/// A count with its thousands set apart, as Finder writes one.
fn grouped(count: u64) -> String {
    let digits = count.to_string();
    let mut text = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

pub(in crate::settings_window) fn history_page(
    lines: Option<u64>,
    problem: Option<String>,
) -> Page {
    let mut rows = vec![
        Row::Toggle {
            id: "reopen-tabs".into(),
            label: "Reopen Tabs at Launch".into(),
            symbol: None,
            on: Preferences::load().reopen_tabs,
            help: None,
        },
        Row::Picker {
            id: "history-lines".into(),
            label: "Lines Saved per Tab".into(),
            value: history_limit_label(lines),
        },
        Row::Note {
            text: "Kept on this device for Reopen Closed Tab. Applies to new tabs.".into(),
            tone: Tone::Secondary,
        },
    ];
    if let Some(problem) = problem {
        rows.push(Row::Note { text: problem, tone: Tone::Danger });
    }
    Page {
        key: "history".into(),
        title: Section::History.title().into(),
        groups: vec![Group { header: None, rows }],
        ..Page::default()
    }
}

pub(super) fn appearance_page() -> Page {
    let prefs = Preferences::load();
    Page {
        key: "Appearance".into(),
        title: Section::Appearance.title().into(),
        groups: vec![
            Group { header: Some("Window".into()), rows: appearance_window_rows(&prefs) },
            Group { header: Some("Terminal Text".into()), rows: appearance_terminal_rows(&prefs) },
            Group { header: None, rows: vec![custom_style_row()] },
        ],
        ..Page::default()
    }
}

/// Edits `style.json`, made from the chosen theme the first time.
pub(in crate::settings_window) const STYLE_EDIT: &str = "style-edit";
/// Shows `style.json` in the Finder.
pub(in crate::settings_window) const STYLE_SHOW: &str = "style-show";

/// Custom Style: the one place a look is customised (`style.json`), with
/// an edit and, where the platform shows files, a reveal.
fn custom_style_row() -> Row {
    use cordis_desktop_core::user_style;
    use cordis_ui::{Icon, RowAction};
    let exists = user_style::path().is_some_and(|path| path.exists());
    let mut actions = vec![RowAction {
        id: STYLE_EDIT.into(),
        icon: Icon::Document,
        help: format!("Edit {}", user_style::FILE_NAME),
        enabled: true,
    }];
    if crate::platform::REVEALS_FILES {
        actions.push(RowAction {
            id: STYLE_SHOW.into(),
            icon: Icon::OpenOutside,
            help: if cfg!(windows) { "Show in File Explorer" } else { "Show in Finder" }.into(),
            enabled: true,
        });
    }
    let value = if exists { user_style::FILE_NAME.into() } else { "None".into() };
    Row::Actions { label: "Custom Style".into(), value, actions }
}

fn appearance_picker(id: &str, label: &str, value: String) -> Row {
    Row::Picker { id: id.into(), label: label.into(), value }
}

/// Appearance, Theme, the glass's opacity while it is Frosted Glass, and
/// the tab layout.
fn appearance_window_rows(prefs: &Preferences) -> Vec<Row> {
    use cordis_desktop_core::appearance::Theme;
    use cordis_desktop_core::appearance_menu::{OPACITY, SCHEME, TAB_LAYOUT, THEME, percent_label};
    let terminal = prefs.terminal;
    let mut rows = vec![
        appearance_picker(SCHEME, "Appearance", terminal.scheme.label().into()),
        appearance_picker(THEME, "Theme", terminal.theme.label().into()),
    ];
    let mut note = None;
    if terminal.theme == Theme::Frosted && crate::platform::GLASS {
        if crate::platform::opaque_required() {
            note = Some(Row::Note {
                text: if cfg!(windows) {
                    "Windows settings require an opaque background."
                } else {
                    "Reduce Transparency is on, so the background stays opaque."
                }
                .into(),
                tone: Tone::Secondary,
            });
        } else if cfg!(windows) {
            use cordis_desktop_core::appearance::{MAX_OPACITY, MIN_OPACITY};
            rows.push(Row::Percentage {
                id: OPACITY.into(),
                label: "Background Opacity".into(),
                value: terminal.opacity,
                min: MIN_OPACITY,
                max: MAX_OPACITY,
            });
        } else {
            let opacity = percent_label(terminal.opacity);
            rows.push(Row::Stepper {
                id: OPACITY.into(),
                label: "Background Opacity".into(),
                value: opacity,
            });
        }
    }
    if crate::platform::GLASS {
        let layout = if terminal.vertical_tabs { "Vertical" } else { "Horizontal" };
        rows.push(appearance_picker(TAB_LAYOUT, "Tabs", layout.into()));
    }
    rows.extend(note);
    rows
}

/// Size, padding, and the faces the grid is drawn in.
fn appearance_terminal_rows(prefs: &Preferences) -> Vec<Row> {
    use cordis_desktop_core::appearance_menu::{
        FACE, FONT_SIZE, IMPORT_FONT, PADDING, WIDE_FACE, face_label, points,
    };
    let faces = crate::pane::font_faces();
    vec![
        appearance_picker(FACE, "Font", face_label(&prefs.fonts.primary, &faces)),
        Row::Stepper {
            id: FONT_SIZE.into(),
            label: "Size".into(),
            value: points(prefs.terminal.font_points),
        },
        appearance_picker(WIDE_FACE, "CJK & Emoji Font", face_label(&prefs.fonts.wide, &faces)),
        Row::Stepper {
            id: PADDING.into(),
            label: "Padding".into(),
            value: points(prefs.terminal.padding),
        },
        Row::Button { id: IMPORT_FONT.into(), title: "Import Font…".into(), destructive: false },
    ]
}

/// `unregistered` names the quick terminal's chords the system refused —
/// ones another app owns — and is empty when there are none.
pub(in crate::settings_window) fn general_page(shortcut: &str, unregistered: &str) -> Page {
    let prefs = cordis_desktop_core::quick::Preferences::load();
    general_rows(shortcut, unregistered, &prefs)
}

fn general_rows(shortcut: &str, unregistered: &str, prefs: &Preferences) -> Page {
    let toggle = |id: &str, label: &str, on: bool| Row::Toggle {
        id: id.into(),
        label: label.into(),
        symbol: None,
        on,
        help: None,
    };
    Page {
        key: "General".into(),
        title: Section::General.title().into(),
        groups: vec![
            Group {
                header: Some("Window".into()),
                // A Mac's sandbox runs no shell of its own (`local_shell`):
                // what it opens at launch is This Mac.
                rows: (crate::platform::local_shell() || crate::platform::this_mac())
                    .then(|| {
                        let label = if crate::platform::local_shell() {
                            "Open a Local Terminal at Launch"
                        } else {
                            "Open This Mac at Launch"
                        };
                        toggle("open-local", label, prefs.open_local)
                    })
                    .into_iter()
                    .chain([
                        #[cfg(windows)]
                        Row::Picker {
                            id: cordis_desktop_core::windows_shell::PICKER.into(),
                            label: "Local Shell".into(),
                            value: if prefs.local_shell.available() {
                                prefs.local_shell.label().into()
                            } else {
                                format!("{} (unavailable)", prefs.local_shell.label())
                            },
                        },
                        toggle("always-on-top", "Keep Window on Top", prefs.always_on_top),
                        Row::Picker {
                            id: "close-window".into(),
                            label: "Closing the Window".into(),
                            value: close_label(prefs.close).into(),
                        },
                        Row::Picker {
                            id: "last-tab".into(),
                            label: "Closing the Last Tab".into(),
                            value: last_tab_label(prefs.quit_after_last_tab).into(),
                        },
                    ])
                    .collect(),
            },
            quick_group(shortcut, unregistered, prefs),
        ]
        .into_iter()
        .chain(keyboard(prefs))
        .chain(other_devices(prefs))
        .chain(cfg!(windows).then(|| Group {
            header: Some("Windows Integration".into()),
            rows: vec![
                Row::Button {
                    id: "ssh-links".into(),
                    title: "Configure SSH Links…".into(),
                    destructive: false,
                },
                Row::Note {
                    text: "Choose Cordis for SSH links in Windows Default apps.".into(),
                    tone: Tone::Secondary,
                },
            ],
        }))
        .collect(),
        ..Page::default()
    }
}

/// Which Option keys are Meta. A Mac's alone: elsewhere Alt is Meta.
fn keyboard(prefs: &Preferences) -> Option<Group> {
    use cordis_desktop_core::option_key::PICKER;
    let rows = vec![
        Row::Picker {
            id: PICKER.into(),
            label: "Option as Meta".into(),
            value: prefs.option_key.label().into(),
        },
        Row::Toggle {
            id: "confirm-paste".into(),
            label: "Confirm Multi-line Paste".into(),
            symbol: None,
            on: prefs.confirm_paste,
            help: None,
        },
    ];
    cfg!(target_os = "macos").then(|| Group { header: Some("Keyboard".into()), rows })
}

/// The tunnel hostname Handoff is also offered at.
pub(in crate::settings_window) const HANDOFF_TUNNEL: &str = "handoff-tunnel";

/// Handoff: the terminal in front, offered to the person's other devices
/// on this Mac's Apple ID. A Mac's alone; the phone is where it is continued.
fn other_devices(prefs: &Preferences) -> Option<Group> {
    let mut rows = vec![Row::Toggle {
        id: "handoff".into(),
        label: "Offer Terminals to My Other Devices".into(),
        symbol: None,
        on: prefs.handoff,
        help: None,
    }];
    // Off the Mac's network, a phone tries this.
    if prefs.handoff {
        rows.push(Row::Field {
            id: HANDOFF_TUNNEL.into(),
            label: "Tunnel".into(),
            value: prefs.handoff_tunnel.clone(),
            placeholder: "handoff.example.com".into(),
            secure: false,
        });
    }
    cfg!(target_os = "macos").then(|| Group { header: Some("Other Devices".into()), rows })
}

/// The quick terminal: on or off, and while on, how it is summoned and
/// how it behaves.
fn quick_group(shortcut: &str, unregistered: &str, prefs: &Preferences) -> Group {
    let mut rows = vec![Row::Toggle {
        id: "quick-enabled".into(),
        label: "Quick Terminal".into(),
        symbol: None,
        on: prefs.enabled,
        help: None,
    }];
    if prefs.enabled {
        rows.extend([
            Row::Command {
                label: "Shortcut".into(),
                value: if shortcut.is_empty() { "None".into() } else { shortcut.into() },
                id: "quick-change".into(),
                title: "Change…".into(),
                destructive: false,
            },
            Row::Toggle {
                id: "quick-autohide".into(),
                label: "Hide When Another App Is Active".into(),
                symbol: None,
                on: prefs.auto_hide,
                help: None,
            },
            Row::Toggle {
                id: "quick-menubar".into(),
                label: if cfg!(windows) { "Show in System Tray" } else { "Show in Menu Bar" }
                    .into(),
                symbol: None,
                on: prefs.menu_bar,
                help: None,
            },
            Row::Button {
                id: "quick-reset".into(),
                title: "Reset Size".into(),
                destructive: false,
            },
        ]);
    }
    rows.push(Row::Note {
        text: "Drops down over any app when you press its shortcut.".into(),
        tone: Tone::Secondary,
    });
    if !unregistered.is_empty() {
        rows.push(Row::Note {
            text: format!("{unregistered} is taken by another app."),
            tone: Tone::Warning,
        });
    }
    Group { header: Some("Quick Terminal".into()), rows }
}

/// What the Close button does, as the picker names it.
pub(in crate::settings_window) fn close_label(close: CloseWindow) -> &'static str {
    match close {
        CloseWindow::Hide => "Hide Cordis",
        CloseWindow::Quit => "Quit Cordis",
    }
}

/// `LastTabPreference`, as the picker names each.
pub(in crate::settings_window) fn last_tab_label(quit: bool) -> &'static str {
    if quit { "Quit Cordis" } else { "Keep Window Open" }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where `general_rows` puts the quick terminal.
    const QUICK_GROUP: usize = 1;

    fn ids(page: &Page, group: usize) -> Vec<String> {
        page.groups[group]
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Button { id, .. } | Row::Command { id, .. } | Row::Toggle { id, .. } => {
                    Some(id.clone())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_quick_terminal_shows_its_settings_only_while_it_is_on() {
        let on = Preferences { enabled: true, ..Preferences::default() };
        let page = general_rows("⌃`", "", &on);
        assert_eq!(
            ids(&page, QUICK_GROUP),
            ["quick-enabled", "quick-change", "quick-autohide", "quick-menubar", "quick-reset"]
        );
        let off = Preferences { enabled: false, ..Preferences::default() };
        assert_eq!(ids(&general_rows("⌃`", "", &off), QUICK_GROUP), ["quick-enabled"]);
        let window = &page.groups[0];
        assert!(window.rows.iter().any(|row| matches!(
            row,
            Row::Picker { id, value, .. } if id == "last-tab" && value == "Keep Window Open"
        )));
    }

    #[cfg(windows)]
    #[test]
    fn the_general_page_shows_the_saved_local_shell() {
        use cordis_desktop_core::windows_shell::{LocalShell, PICKER};

        let prefs =
            Preferences { local_shell: LocalShell::CommandPrompt, ..Preferences::default() };
        let page = general_rows("", "", &prefs);
        assert!(page.groups[0].rows.iter().any(|row| matches!(
            row,
            Row::Picker { id, value, .. } if id == PICKER && value == "Command Prompt"
        )));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn option_as_meta_shows_the_saved_choice() {
        use cordis_desktop_core::option_key::{OptionKey, PICKER};
        let page = general_rows("", "", &Preferences::default());
        let shown = |page: &Page| {
            page.groups.iter().flat_map(|group| &group.rows).find_map(|row| match row {
                Row::Picker { id, value, .. } if id == PICKER => Some(value.clone()),
                _ => None,
            })
        };
        assert_eq!(shown(&page).as_deref(), Some("Automatic"));
        let left = Preferences { option_key: OptionKey::Left, ..Preferences::default() };
        assert_eq!(shown(&general_rows("", "", &left)).as_deref(), Some("Left Option"));
    }

    #[test]
    fn a_shortcut_another_app_owns_is_said_under_the_group() {
        let on = Preferences { enabled: true, ..Preferences::default() };
        let page = general_rows("⌃`", "⌃`", &on);
        assert!(page.groups[QUICK_GROUP].rows.iter().any(|row| matches!(
            row,
            Row::Note { text, tone: Tone::Warning } if text == "⌃` is taken by another app."
        )));
    }

    #[test]
    fn quitting_after_the_last_tab_is_kept_where_the_mac_keeps_it() {
        let quit = Preferences { quit_after_last_tab: true, ..Preferences::default() };
        assert!(quit.to_json().contains(r#""closeLastTab":"quit""#));
        assert!(Preferences::parse(&quit.to_json()).quit_after_last_tab);
        assert!(!Preferences::parse(&Preferences::default().to_json()).quit_after_last_tab);
        assert!(!Preferences::parse("{}").quit_after_last_tab);
        assert_eq!(last_tab_label(true), "Quit Cordis");
    }

    #[test]
    fn history_counts_read_with_their_thousands_apart() {
        assert_eq!(history_limit_label(Some(10_000)), "10,000 lines");
        assert_eq!(history_limit_label(Some(1_000)), "1,000 lines");
        assert_eq!(history_limit_label(Some(100)), "100 lines");
        assert_eq!(history_limit_label(None), "Unlimited");
    }
}
