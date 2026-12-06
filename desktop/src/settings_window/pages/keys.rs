//! Settings ▸ Key Bindings (`KeyBindingSettings`): every command and its
//! two shortcuts, found by name or chord, grouped by feature or not.
//! A shortcut is recorded by pressing it; one that two commands share is
//! marked, and a command changed from its default resets on its own.

use cordis_desktop_core::keys::KeyBinding;
use cordis_desktop_core::settings::Section;
use cordis_ui::{Group, Page, Row, Slot, Tone};

/// The page's own state: what is searched for, how it is laid out, which
/// slot is listening, and what the last change could not do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct KeysForm {
    pub query: String,
    pub ungrouped: bool,
    pub recording: Option<(String, usize)>,
    pub problem: Option<String>,
}

/// One command as the page lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeyEntry {
    pub id: String,
    pub title: String,
    pub group: String,
    pub slots: [Option<KeyBinding>; 2],
    /// Changed from its default: it has a Reset of its own.
    pub modified: bool,
}

/// Action ids: `<verb>:<slot>:<command>`, or `<verb>:<command>`.
pub(in crate::settings_window) const RECORD: &str = "key-record:";
pub(in crate::settings_window) const CLEAR: &str = "key-clear:";
pub(in crate::settings_window) const RESET: &str = "key-reset:";
pub(in crate::settings_window) const SEARCH: &str = "key-search";
pub(in crate::settings_window) const GROUPED: &str = "key-grouped";

pub(in crate::settings_window) fn key_bindings_page(entries: &[KeyEntry], form: &KeysForm) -> Page {
    let shared = shared_chords(entries);
    let shown: Vec<&KeyEntry> =
        entries.iter().filter(|entry| matches(entry, &form.query)).collect();
    let mut groups = vec![Group { header: None, rows: header_rows(form, !shared.is_empty()) }];
    if shown.is_empty() {
        groups[0].rows.push(Row::Note {
            text: format!("No commands match “{}”.", form.query.trim()),
            tone: Tone::Secondary,
        });
    }
    let row = |entry: &&KeyEntry| command_row(entry, form, &shared);
    if form.ungrouped {
        if !shown.is_empty() {
            groups.push(Group { header: None, rows: shown.iter().map(row).collect() });
        }
    } else {
        let mut names: Vec<&str> = Vec::new();
        for entry in &shown {
            if !names.contains(&entry.group.as_str()) {
                names.push(&entry.group);
            }
        }
        groups.extend(names.into_iter().map(|name| Group {
            header: Some(name.into()),
            rows: shown.iter().filter(|entry| entry.group == name).map(row).collect(),
        }));
    }
    groups.extend(key_bar_group());
    Page {
        key: "key-bindings".into(),
        title: Section::KeyBindings.title().into(),
        groups,
        ..Page::default()
    }
}

/// A key bar key moved a place earlier or later: the action ids.
pub(in crate::settings_window) const BAR_EARLIER: &str = "keybar-earlier:";
pub(in crate::settings_window) const BAR_LATER: &str = "keybar-later:";

/// The phone's key bar, in its order, each key moved up or down. A phone's
/// alone: a Mac has no bar.
fn key_bar_group() -> Option<Group> {
    if !cfg!(target_os = "ios") {
        return None;
    }
    use cordis_ui::phone::bar_order;
    let order = bar_order(&cordis_desktop_core::quick::Preferences::load().key_bar);
    let last = order.len().saturating_sub(1);
    let rows = order
        .iter()
        .enumerate()
        .map(|(at, key)| Row::Actions {
            label: key.label().into(),
            value: String::new(),
            actions: vec![
                cordis_ui::RowAction {
                    id: format!("{BAR_EARLIER}{}", key.name()),
                    icon: cordis_ui::Icon::ChevronUp,
                    help: "Move Up".into(),
                    enabled: at > 0,
                },
                cordis_ui::RowAction {
                    id: format!("{BAR_LATER}{}", key.name()),
                    icon: cordis_ui::Icon::ChevronDown,
                    help: "Move Down".into(),
                    enabled: at < last,
                },
            ],
        })
        .collect();
    Some(Group { header: Some("Key Bar".into()), rows })
}

fn header_rows(form: &KeysForm, conflicts: bool) -> Vec<Row> {
    let mut rows = vec![
        Row::Search {
            id: SEARCH.into(),
            value: form.query.clone(),
            placeholder: "Search commands or shortcuts".into(),
        },
        Row::Toggle {
            id: GROUPED.into(),
            label: "Group by Menu".into(),
            symbol: None,
            on: !form.ungrouped,
            help: None,
        },
    ];
    if form.recording.is_some() {
        rows.push(Row::Note {
            text: "Type a shortcut. Delete removes it; Escape keeps it.".into(),
            tone: Tone::Secondary,
        });
    }
    if let Some(problem) = &form.problem {
        rows.push(Row::Note { text: problem.clone(), tone: Tone::Danger });
    }
    if conflicts {
        rows.push(Row::Note {
            text: "A shortcut in orange belongs to two commands and works for only one.".into(),
            tone: Tone::Warning,
        });
    }
    rows
}

/// A chord more than one command has: it reaches only one of them.
fn shared_chords(entries: &[KeyEntry]) -> Vec<KeyBinding> {
    let all: Vec<&KeyBinding> =
        entries.iter().flat_map(|entry| entry.slots.iter().flatten()).collect();
    let mut shared: Vec<KeyBinding> = Vec::new();
    for chord in &all {
        if all.iter().filter(|other| *other == chord).count() > 1 && !shared.contains(chord) {
            shared.push((*chord).clone());
        }
    }
    shared
}

/// By title or by any chord, as stored or as written, ignoring case.
fn matches(entry: &KeyEntry, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || entry.title.to_lowercase().contains(&query)
        || entry.slots.iter().flatten().any(|chord| {
            chord.label().to_lowercase().contains(&query)
                || chord.symbols().to_lowercase().contains(&query)
        })
}

/// The command, its two wells, and its reset once changed.
fn command_row(entry: &KeyEntry, form: &KeysForm, shared: &[KeyBinding]) -> Row {
    let slot = |index: usize| -> Slot {
        let chord = entry.slots[index].as_ref();
        Slot {
            id: format!("{RECORD}{index}:{}", entry.id),
            chord: chord.map(KeyBinding::symbols).unwrap_or_default(),
            listening: form.recording.as_ref() == Some(&(entry.id.clone(), index)),
            conflict: chord.is_some_and(|chord| shared.contains(chord)),
        }
    };
    Row::Shortcut {
        title: entry.title.clone(),
        slots: [slot(0), slot(1)],
        reset: entry.modified.then(|| format!("{RESET}{}", entry.id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, group: &str, primary: Option<&str>, modified: bool) -> KeyEntry {
        KeyEntry {
            id: id.into(),
            title: format!("Do {id}"),
            group: group.into(),
            slots: [primary.and_then(KeyBinding::parse), None],
            modified,
        }
    }

    fn rows(page: &Page) -> Vec<(String, [Slot; 2], Option<String>)> {
        page.groups
            .iter()
            .flat_map(|group| &group.rows)
            .filter_map(|row| match row {
                Row::Shortcut { title, slots, reset } => {
                    Some((title.clone(), slots.clone(), reset.clone()))
                }
                _ => None,
            })
            .collect()
    }

    fn entries() -> Vec<KeyEntry> {
        vec![
            entry("newTab", "File", Some("Cmd+t"), false),
            entry("zen", "View", Some("Cmd+Shift+z"), true),
            entry("plugin.open", "Plugin Shortcuts", Some("Cmd+t"), false),
            entry("minimize", "Window", None, false),
        ]
    }

    #[test]
    fn commands_are_grouped_by_feature_or_listed_together() {
        let grouped = key_bindings_page(&entries(), &KeysForm::default());
        let headers: Vec<_> = grouped.groups.iter().filter_map(|g| g.header.clone()).collect();
        assert_eq!(headers, ["File", "View", "Plugin Shortcuts", "Window"]);
        let flat =
            key_bindings_page(&entries(), &KeysForm { ungrouped: true, ..KeysForm::default() });
        let headers: Vec<_> = flat.groups.iter().filter_map(|g| g.header.clone()).collect();
        assert!(headers.is_empty());
        assert_eq!(rows(&flat).len(), 4);
    }

    #[test]
    fn a_shared_chord_is_marked_and_a_changed_command_resets_alone() {
        let page = key_bindings_page(&entries(), &KeysForm::default());
        let shown = rows(&page);
        let new_tab = KeyBinding::parse("Cmd+t").unwrap().symbols();
        assert_eq!(shown[0].1[0].chord, new_tab);
        assert!(shown[0].1[0].conflict);
        assert!(shown[0].1[1].chord.is_empty());
        assert!(!shown[1].1[0].conflict);
        assert_eq!(shown[1].2.as_deref(), Some("key-reset:zen"));
        assert_eq!(shown[0].2, None);
        assert_eq!(shown[3].1[0].id, "key-record:0:minimize");
        assert_eq!(shown[3].1[1].id, "key-record:1:minimize");
        assert!(
            page.groups[0]
                .rows
                .iter()
                .any(|row| matches!(row, Row::Note { tone: Tone::Warning, .. }))
        );
    }

    #[test]
    fn search_finds_titles_and_chords_and_a_listening_slot_says_so() {
        let form = KeysForm {
            query: "SHIFT+cmd".into(),
            recording: Some(("zen".into(), 1)),
            problem: Some("⌘T is assigned to New Tab.".into()),
            ..KeysForm::default()
        };
        let page = key_bindings_page(&entries(), &form);
        let shown = rows(&page);
        assert_eq!(shown.len(), 1);
        assert!(shown[0].1[1].listening);
        assert!(
            page.groups[0]
                .rows
                .iter()
                .any(|row| matches!(row, Row::Note { tone: Tone::Danger, .. }))
        );
        let none = key_bindings_page(
            &entries(),
            &KeysForm { query: "nothing".into(), ..KeysForm::default() },
        );
        assert!(rows(&none).is_empty());
    }
}
