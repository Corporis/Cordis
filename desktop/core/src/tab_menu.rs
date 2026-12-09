//! The menus a terminal has.
//!
//! A chip's: New Terminal; the tab's terminals,
//! the focused one checked; the four splits and Join All Splits; Rename
//! Terminal; Close Terminal. The terminal's own, on a right click, is
//! short: what a link under the pointer offers; Copy and Paste; Split
//! Right and Split Down; each plugin's commands under its name; and what
//! the system offers every app's text — AutoFill, Dictation, Emoji &
//! Symbols. Managing terminals is the chip's. A phone's is its own
//! (`phone_menu`). The platform draws them (`platform::menu`).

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
    /// Index into [`Menu::system`]: an item the system offers.
    System(u16),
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
    /// The plugin's name, which a terminal's menu files its commands under.
    pub name: String,
    pub id: String,
    pub title: String,
}

/// An item the system offers every app's text, such as macOS's AutoFill.
/// `path` is where the platform finds it again; `items`, when there are
/// any, make it a submenu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemOffer {
    pub title: String,
    pub enabled: bool,
    pub path: Vec<usize>,
    pub items: Vec<SystemOffer>,
}

/// What a terminal's own menu offers besides its splits.
#[derive(Clone, Copy, Debug, Default)]
pub struct TerminalOffers<'a> {
    /// Text is selected, so Copy has something to copy.
    pub selection: bool,
    /// The clipboard holds something, so Paste has something to paste.
    pub clipboard: bool,
    /// The link under the pointer is a web address.
    pub web: bool,
    /// What plugins offer for a path under the pointer.
    pub files: &'a [FileOffer],
    pub commands: &'a [CommandOffer],
    pub system: &'a [SystemOffer],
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
    system: Vec<Vec<usize>>,
}

impl Menu {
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

    /// Where the platform finds the item `Choice::System` names.
    pub fn system(&self, index: u16) -> Option<&[usize]> {
        self.system.get(usize::from(index)).map(Vec::as_slice)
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
            let entry = self.command(command);
            self.entries.push(entry);
        }
    }

    /// Each plugin's commands in a submenu under its name, in the order
    /// the plugins first offered one.
    fn plugin_submenus(&mut self, commands: &[CommandOffer]) {
        if commands.is_empty() {
            return;
        }
        self.entries.push(Entry::Separator);
        let mut plugins: Vec<&CommandOffer> = Vec::new();
        for command in commands {
            if !plugins.iter().any(|seen| seen.plugin == command.plugin) {
                plugins.push(command);
            }
        }
        for plugin in plugins {
            let entries = commands
                .iter()
                .filter(|command| command.plugin == plugin.plugin)
                .map(|command| self.command(command))
                .collect();
            self.entries.push(Entry::Submenu { title: plugin.name.clone(), entries });
        }
    }

    fn command(&mut self, command: &CommandOffer) -> Entry {
        let index = u16::try_from(self.plugins.len()).unwrap_or(u16::MAX);
        self.plugins.push((command.plugin.clone(), command.id.clone()));
        self.item(&command.title, true, false, Choice::Plugin(index))
    }

    /// A path's offers, then Copy Path, then a separator.
    fn files(&mut self, offers: &[FileOffer]) {
        if offers.is_empty() {
            return;
        }
        for offer in offers {
            let index = u16::try_from(self.files.len()).unwrap_or(u16::MAX);
            self.files.push((offer.plugin.clone(), offer.id.clone()));
            self.push(&offer.title, true, Choice::Link(index));
        }
        self.push("Copy Path", true, Choice::CopyLink);
        self.entries.push(Entry::Separator);
    }

    /// The link under the pointer: a web address's two items, or what the
    /// plugins offer for a path.
    fn link(&mut self, web: bool, files: &[FileOffer]) {
        if web {
            self.push("Open Link", true, Choice::OpenLink);
            self.push("Copy Link", true, Choice::CopyLink);
            self.entries.push(Entry::Separator);
        } else {
            self.files(files);
        }
    }

    fn system_offers(&mut self, offers: &[SystemOffer]) {
        if offers.is_empty() {
            return;
        }
        self.entries.push(Entry::Separator);
        let entries = self.system_entries(offers);
        self.entries.extend(entries);
    }

    fn system_entries(&mut self, offers: &[SystemOffer]) -> Vec<Entry> {
        offers
            .iter()
            .map(|offer| {
                if offer.items.is_empty() {
                    let index = u16::try_from(self.system.len()).unwrap_or(u16::MAX);
                    self.system.push(offer.path.clone());
                    self.item(&offer.title, offer.enabled, false, Choice::System(index))
                } else {
                    let entries = self.system_entries(&offer.items);
                    Entry::Submenu { title: offer.title.clone(), entries }
                }
            })
            .collect()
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

/// The terminal's own menu, on a right click.
pub fn terminal_menu(
    state: &Workspaces,
    id: PaneId,
    terminals: &impl Terminals,
    offers: &TerminalOffers,
) -> Menu {
    let mut menu = Menu::default();
    if state.containing(id).is_none() {
        return menu;
    }
    menu.link(offers.web, offers.files);
    menu.push("Copy", offers.selection, Choice::CopySelection);
    menu.push("Paste", offers.clipboard, Choice::Paste);
    menu.entries.push(Entry::Separator);
    let can_split = terminals.can_split(id);
    menu.push("Split Right", can_split, Choice::Split(Direction::Right));
    menu.push("Split Down", can_split, Choice::Split(Direction::Down));
    menu.plugin_submenus(offers.commands);
    menu.system_offers(offers.system);
    menu
}

/// A phone's terminal menu, under its own Select, Copy and Paste: a new
/// terminal, Rename and Close — a phone has no chips — then what the link
/// under the finger offers.
pub fn phone_menu(
    state: &Workspaces,
    id: PaneId,
    terminals: &impl Terminals,
    web: bool,
    files: &[FileOffer],
) -> Menu {
    let mut menu = Menu::default();
    if state.containing(id).is_none() {
        return menu;
    }
    menu.push("New Terminal", true, Choice::NewTab);
    menu.entries.push(Entry::Separator);
    menu.push("Rename Terminal", terminals.can_rename(), Choice::Rename);
    menu.push("Close Terminal", true, Choice::Close);
    menu.entries.push(Entry::Separator);
    menu.link(web, files);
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

    fn detach() -> CommandOffer {
        CommandOffer {
            plugin: "tmux".into(),
            name: "tmux".into(),
            id: "detach".into(),
            title: "Detach Session".into(),
        }
    }

    fn autofill() -> Vec<SystemOffer> {
        let leaf = |title: &str, path: Vec<usize>| SystemOffer {
            title: title.into(),
            enabled: true,
            path,
            items: Vec::new(),
        };
        vec![
            SystemOffer {
                title: "AutoFill".into(),
                enabled: true,
                path: vec![14],
                items: vec![leaf("Contact…", vec![14, 0]), leaf("Passwords…", vec![14, 1])],
            },
            SystemOffer { enabled: false, ..leaf("Start Dictation…", vec![15]) },
        ]
    }

    #[test]
    fn the_terminal_menu_is_short_and_ends_with_what_the_system_offers() {
        let system = autofill();
        let offers = TerminalOffers { selection: true, system: &system, ..Default::default() };
        let menu = terminal_menu(&split(), PaneId(2), &Local, &offers);
        assert_eq!(
            titles(&menu.entries),
            [
                "Copy",
                "Paste (off)",
                "—",
                "Split Right",
                "Split Down",
                "—",
                "AutoFill ▸ Contact…, Passwords…",
                "Start Dictation… (off)",
            ]
        );
        let Entry::Submenu { entries, .. } = &menu.entries[6] else { panic!() };
        let Entry::Item { choice, .. } = entries[1] else { panic!() };
        let Some(Choice::System(index)) = menu.choice(choice) else { panic!() };
        assert_eq!(menu.system(index), Some(&[14, 1][..]));
    }

    #[test]
    fn a_web_link_comes_first() {
        let offers = TerminalOffers { web: true, ..Default::default() };
        let shown = titles(&terminal_menu(&split(), PaneId(2), &Local, &offers).entries);
        assert_eq!(&shown[..4], ["Open Link", "Copy Link", "—", "Copy (off)"]);
        let plain = terminal_menu(&split(), PaneId(2), &Local, &TerminalOffers::default());
        assert!(!titles(&plain.entries).contains(&"Open Link".to_owned()));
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
    fn a_plugins_commands_follow_the_chip_menu_and_sit_under_its_name_in_the_terminals() {
        let commands = [detach()];
        let menu = tab_menu(&split(), PaneId(1), &Local, &commands);
        let shown = titles(&menu.entries);
        assert_eq!(&shown[shown.len() - 2..], ["—", "Detach Session"]);
        let Entry::Item { choice, .. } = menu.entries.last().unwrap() else { panic!() };
        assert_eq!(menu.choice(*choice), Some(Choice::Plugin(0)));
        assert_eq!(menu.plugin(0), Some(("tmux".into(), "detach".into())));

        let files = CommandOffer {
            plugin: "files".into(),
            name: "Files".into(),
            id: "refresh".into(),
            title: "Refresh".into(),
        };
        let attach = CommandOffer { id: "attach".into(), title: "0".into(), ..detach() };
        let commands = [detach(), files, attach];
        let offers = TerminalOffers { commands: &commands, ..Default::default() };
        let terminal = terminal_menu(&split(), PaneId(2), &Local, &offers);
        assert!(titles(&terminal.entries).ends_with(&[
            "—".into(),
            "tmux ▸ Detach Session, 0".into(),
            "Files ▸ Refresh".into(),
        ]));
        let Some(Entry::Submenu { entries, .. }) = terminal.entries.iter().rev().nth(1) else {
            panic!()
        };
        let Entry::Item { choice, .. } = entries[1] else { panic!() };
        let Some(Choice::Plugin(index)) = terminal.choice(choice) else { panic!() };
        assert_eq!(terminal.plugin(index), Some(("tmux".into(), "attach".into())));
    }

    #[test]
    fn a_path_offer_comes_first_and_copy_path_follows_it() {
        let files =
            [FileOffer { plugin: "browser".into(), id: "open".into(), title: "Quick Look".into() }];
        let offers = TerminalOffers { files: &files, ..Default::default() };
        let menu = terminal_menu(&split(), PaneId(2), &Local, &offers);
        let shown = titles(&menu.entries);
        assert_eq!(&shown[..4], ["Quick Look", "Copy Path", "—", "Copy (off)"]);
        let Entry::Item { choice, .. } = &menu.entries[0] else { panic!() };
        assert_eq!(menu.choice(*choice), Some(Choice::Link(0)));
        assert_eq!(menu.file(0), Some(("browser".into(), "open".into())));
    }
}
