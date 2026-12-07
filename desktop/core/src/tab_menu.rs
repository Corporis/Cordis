//! The menus a terminal has.
//!
//! A chip's: New Terminal; the tab's terminals,
//! the focused one checked; the four splits and Join All Splits; Rename
//! Terminal; Close Terminal. The terminal's own, on a right click
//! (`TabSet.terminalMenu`, `KeyCaptureView.menu`): Switch Terminal; New
//! Terminal and New Tab; the splits; Rename and Close; and, over a link,
//! what the link offers. The platform draws them (`platform::menu`).

use crate::split::{Direction, PaneId};
use crate::workspaces::Workspaces;

/// What a chosen item does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    NewTerminal,
    NewTab,
    Select(PaneId),
    Split(Direction),
    JoinSplits,
    Rename,
    Close,
    OpenLink,
    CopyLink,
    CopySelection,
    Paste,
    /// Index into [`Menu::plugin`].
    Plugin(u16),
    /// Index into [`Menu::file`]: a plugin's offer for a printed path.
    Link(u16),
}

/// What a plugin will do with the path under the pointer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileOffer {
    pub plugin: String,
    pub id: String,
    pub title: String,
}

/// A command an attachment is offering, for the end of a menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOffer {
    pub plugin: String,
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// `choice` is the index the platform answers with.
    Item {
        title: String,
        enabled: bool,
        checked: bool,
        choice: usize,
    },
    Submenu {
        title: String,
        entries: Vec<Entry>,
    },
    Separator,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Menu {
    pub entries: Vec<Entry>,
    choices: Vec<Choice>,
    plugins: Vec<(String, String)>,
    files: Vec<(String, String)>,
}

impl Menu {
    /// Add editing actions to the Windows terminal menu. Existing entries
    /// keep their choice indices, including plugin commands and file actions.
    pub fn with_terminal_editing(mut self, can_copy: bool, can_paste: bool, web: bool) -> Self {
        for entry in &mut self.entries {
            if let Entry::Item { title, choice, .. } = entry
                && self.choices.get(*choice) == Some(&Choice::CopyLink)
            {
                *title = if web { "Copy Link" } else { "Copy Path" }.into();
            }
        }
        let copy = self.item("Copy", can_copy, false, Choice::CopySelection);
        let paste = self.item("Paste", can_paste, false, Choice::Paste);
        self.entries.splice(0..0, [copy, paste, Entry::Separator]);
        self
    }

    /// What the item the platform answered with does.
    pub fn choice(&self, answered: usize) -> Option<Choice> {
        self.choices.get(answered).copied()
    }

    /// The plugin command `Choice::Plugin` names: the plugin's id, then the command's.
    pub fn plugin(&self, index: u16) -> Option<(String, String)> {
        self.plugins.get(usize::from(index)).cloned()
    }

    /// The path action `Choice::Link` names: the plugin's id, then the action's.
    pub fn file(&self, index: u16) -> Option<(String, String)> {
        self.files.get(usize::from(index)).cloned()
    }

    fn item(&mut self, title: &str, enabled: bool, checked: bool, choice: Choice) -> Entry {
        self.choices.push(choice);
        Entry::Item { title: title.to_owned(), enabled, checked, choice: self.choices.len() - 1 }
    }

    fn push(&mut self, title: &str, enabled: bool, choice: Choice) {
        let entry = self.item(title, enabled, false, choice);
        self.entries.push(entry);
    }

    fn terminals(
        &mut self,
        state: &Workspaces,
        id: PaneId,
        terminals: &impl Terminals,
    ) -> Vec<Entry> {
        let Some(page) = state.containing(id) else { return Vec::new() };
        page.terminals
            .iter()
            .map(|other| {
                self.item(
                    &terminals.menu_title(*other),
                    true,
                    page.focused == *other,
                    Choice::Select(*other),
                )
            })
            .collect()
    }

    fn splits(&mut self, state: &Workspaces, id: PaneId, terminals: &impl Terminals) {
        let can_split = terminals.can_split(id);
        for (title, direction) in [
            ("Split Left", Direction::Left),
            ("Split Right", Direction::Right),
            ("Split Up", Direction::Up),
            ("Split Down", Direction::Down),
        ] {
            self.push(title, can_split, Choice::Split(direction));
        }
        let joined = state.containing(id).is_none_or(|page| page.layout.is_none());
        self.push("Join All Splits", !joined, Choice::JoinSplits);
    }

    fn commands(&mut self, commands: &[CommandOffer]) {
        if commands.is_empty() {
            return;
        }
        self.entries.push(Entry::Separator);
        for command in commands {
            let index = u16::try_from(self.plugins.len()).unwrap_or(u16::MAX);
            self.plugins.push((command.plugin.clone(), command.id.clone()));
            self.push(&command.title, true, Choice::Plugin(index));
        }
    }

    fn files(&mut self, offers: &[FileOffer]) {
        if offers.is_empty() {
            return;
        }
        self.entries.push(Entry::Separator);
        for offer in offers {
            let index = u16::try_from(self.files.len()).unwrap_or(u16::MAX);
            self.files.push((offer.plugin.clone(), offer.id.clone()));
            self.push(&offer.title, true, Choice::Link(index));
        }
        self.push("Copy", true, Choice::CopyLink);
    }
}

/// What the menus need to know about each terminal.
pub trait Terminals {
    /// The chip's title and the state's name: `ssh 1 — Connected`.
    fn menu_title(&self, id: PaneId) -> String;
    /// A split needs a live shell, or one on this machine.
    fn can_split(&self, id: PaneId) -> bool;
    /// Rename edits the chip in place; `false` until the chip can.
    fn can_rename(&self) -> bool;
}

/// The chip of `id`.
pub fn tab_menu(
    state: &Workspaces,
    id: PaneId,
    terminals: &impl Terminals,
    commands: &[CommandOffer],
) -> Menu {
    let mut menu = Menu::default();
    let Some(page) = state.containing(id) else {
        menu.push("Close Tab", true, Choice::Close);
        menu.commands(commands);
        return menu;
    };
    let terminal = if page.terminals.contains(&id) { id } else { page.focused };
    menu.push("New Terminal", true, Choice::NewTerminal);
    menu.entries.push(Entry::Separator);
    let list = menu.terminals(state, terminal, terminals);
    menu.entries.extend(list);
    menu.entries.push(Entry::Separator);
    menu.splits(state, terminal, terminals);
    menu.entries.push(Entry::Separator);
    menu.push("Rename Terminal", terminals.can_rename(), Choice::Rename);
    menu.push("Close Terminal", true, Choice::Close);
    menu.commands(commands);
    menu
}

/// The terminal's own menu.
/// `link` is a web address under the pointer. `files` is what plugins offer
/// for a printed path; a web address does not ask them.
pub fn terminal_menu(
    state: &Workspaces,
    id: PaneId,
    terminals: &impl Terminals,
    link: bool,
    files: &[FileOffer],
    commands: &[CommandOffer],
) -> Menu {
    let mut menu = Menu::default();
    if state.containing(id).is_none() {
        return menu;
    }
    let list = menu.terminals(state, id, terminals);
    menu.entries.push(Entry::Submenu { title: "Switch Terminal".into(), entries: list });
    menu.entries.push(Entry::Separator);
    menu.push("New Terminal", true, Choice::NewTerminal);
    menu.push("New Tab", true, Choice::NewTab);
    menu.splits(state, id, terminals);
    menu.entries.push(Entry::Separator);
    menu.push("Rename Terminal", terminals.can_rename(), Choice::Rename);
    menu.push("Close Terminal", true, Choice::Close);
    if link {
        menu.entries.push(Entry::Separator);
        menu.push("Open Link", true, Choice::OpenLink);
        menu.push("Copy", true, Choice::CopyLink);
    } else {
        menu.files(files);
    }
    menu.commands(commands);
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Local;

    impl Terminals for Local {
        fn menu_title(&self, id: PaneId) -> String {
            format!("Terminal {} — Connected", id.0)
        }
        fn can_split(&self, _: PaneId) -> bool {
            true
        }
        fn can_rename(&self) -> bool {
            false
        }
    }

    fn titles(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| match entry {
                Entry::Item { title, enabled, checked, .. } => {
                    format!(
                        "{title}{}{}",
                        if *checked { " ✓" } else { "" },
                        if *enabled { "" } else { " (off)" }
                    )
                }
                Entry::Submenu { title, entries } => {
                    format!("{title} ▸ {}", titles(entries).join(", "))
                }
                Entry::Separator => "—".to_owned(),
            })
            .collect()
    }

    fn split() -> Workspaces {
        Workspaces::default().adopting(PaneId(1), None).splitting(
            PaneId(1),
            PaneId(2),
            Direction::Right,
        )
    }

    #[test]
    fn windows_editing_keeps_the_link_action_and_its_choice() {
        let menu = terminal_menu(&split(), PaneId(2), &Local, true, &[], &[]);
        let link_index =
            menu.choices.iter().position(|choice| *choice == Choice::CopyLink).unwrap();
        let menu = menu.with_terminal_editing(false, true, true);
        assert_eq!(titles(&menu.entries[..3]), ["Copy (off)", "Paste", "—"]);
        let Entry::Item { choice: copy, .. } = menu.entries[0] else { panic!() };
        let Entry::Item { choice: paste, .. } = menu.entries[1] else { panic!() };
        assert_eq!(menu.choice(copy), Some(Choice::CopySelection));
        assert_eq!(menu.choice(paste), Some(Choice::Paste));
        assert_eq!(menu.choice(link_index), Some(Choice::CopyLink));
        assert!(menu.entries.iter().any(|entry| matches!(entry,
            Entry::Item { title, choice, .. } if title == "Copy Link" && *choice == link_index
        )));
    }

    #[test]
    fn the_chip_menu_is_the_mac_tab_menu() {
        let menu = tab_menu(&split(), PaneId(1), &Local, &[]);
        assert_eq!(
            titles(&menu.entries),
            [
                "New Terminal",
                "—",
                "Terminal 1 — Connected",
                "Terminal 2 — Connected ✓",
                "—",
                "Split Left",
                "Split Right",
                "Split Up",
                "Split Down",
                "Join All Splits",
                "—",
                "Rename Terminal (off)",
                "Close Terminal",
            ]
        );
        let Entry::Item { choice, .. } = menu.entries[3] else { panic!() };
        assert_eq!(menu.choice(choice), Some(Choice::Select(PaneId(2))));
    }

    #[test]
    fn the_terminal_menu_is_the_mac_terminal_menu_and_a_link_adds_its_own() {
        let menu = terminal_menu(&split(), PaneId(2), &Local, true, &[], &[]);
        assert_eq!(
            titles(&menu.entries),
            [
                "Switch Terminal ▸ Terminal 1 — Connected, Terminal 2 — Connected ✓",
                "—",
                "New Terminal",
                "New Tab",
                "Split Left",
                "Split Right",
                "Split Up",
                "Split Down",
                "Join All Splits",
                "—",
                "Rename Terminal (off)",
                "Close Terminal",
                "—",
                "Open Link",
                "Copy",
            ]
        );
        assert!(
            !titles(&terminal_menu(&split(), PaneId(2), &Local, false, &[], &[]).entries)
                .contains(&"Open Link".to_owned())
        );
    }

    #[test]
    fn join_is_off_without_a_split() {
        let state = Workspaces::default().adopting(PaneId(1), None);
        assert!(
            titles(&tab_menu(&state, PaneId(1), &Local, &[]).entries)
                .contains(&"Join All Splits (off)".to_owned())
        );
    }

    #[test]
    fn a_plugins_commands_follow_the_menu() {
        let commands = [CommandOffer {
            plugin: "plugin".into(),
            id: "detach".into(),
            title: "Detach Session".into(),
        }];
        let menu = tab_menu(&split(), PaneId(1), &Local, &commands);
        let shown = titles(&menu.entries);
        assert_eq!(&shown[shown.len() - 2..], ["—", "Detach Session"]);
        let Entry::Item { choice, .. } = menu.entries.last().unwrap() else { panic!() };
        assert_eq!(menu.choice(*choice), Some(Choice::Plugin(0)));
        assert_eq!(menu.plugin(0), Some(("plugin".into(), "detach".into())));
        let terminal = terminal_menu(&split(), PaneId(2), &Local, false, &[], &commands);
        assert!(titles(&terminal.entries).ends_with(&["—".into(), "Detach Session".into()]));
    }

    #[test]
    fn a_path_offer_follows_close_and_copy_follows_it() {
        let files =
            [FileOffer { plugin: "browser".into(), id: "open".into(), title: "Quick Look".into() }];
        let commands = [CommandOffer {
            plugin: "plugin".into(),
            id: "detach".into(),
            title: "Detach Session".into(),
        }];
        let menu = terminal_menu(&split(), PaneId(2), &Local, false, &files, &commands);
        let shown = titles(&menu.entries);
        let close = shown.iter().position(|title| title == "Close Terminal").expect("close");
        assert_eq!(
            &shown[close..],
            ["Close Terminal", "—", "Quick Look", "Copy", "—", "Detach Session"]
        );
        let Entry::Item { choice, .. } = &menu.entries[close + 2] else { panic!() };
        assert_eq!(menu.choice(*choice), Some(Choice::Link(0)));
        assert_eq!(menu.file(0), Some(("browser".into(), "open".into())));
    }
}
