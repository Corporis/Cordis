//! Workspace commands shared by the menu bar, keyboard, and command palette.

use std::collections::HashMap;

use cordis_desktop_core::keys::KeyBinding;
use cordis_desktop_core::split::Direction;
use cordis_ui_gpui::edit;
use gpui::{App, Keystroke, WindowHandle};

use crate::workspace::Desktop;

// The app's own verbs, which no window owns: AppKit's standard ones on a Mac.
gpui::actions!(cordis, [About, KeyboardShortcuts, HideApp, HideOthers, ShowAll]);

/// A plugin's item in the Plugins menu: its panel, or one of its commands.
#[derive(Clone, Debug, PartialEq, Eq, gpui::Action)]
#[action(namespace = cordis, no_json)]
pub(crate) struct PluginItem {
    pub plugin: String,
    /// `None` opens the plugin's panel.
    pub command: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, gpui::Action)]
#[action(namespace = cordis, no_json)]
pub(crate) enum Command {
    Settings,
    Quit,
    OpenPath,
    NewTab,
    RenameTab,
    ReopenTab,
    NewTerminal,
    CloseTerminal,
    CloseTab,
    CloseWindow,
    Copy,
    Paste,
    /// Find in the terminal in front, on the host bar.
    Find,
    FindNext,
    FindPrevious,
    /// The shell prompts the far side marks (OSC 133).
    PreviousPrompt,
    NextPrompt,
    CopyLastOutput,
    ChangeHost,
    ConnectSsh,
    ConnectTunnel,
    ManageHosts,
    Host(usize),
    Palette,
    QuickSwitch,
    QuickTerminal,
    ToggleTabs,
    Zen,
    PreviousTab,
    NextTab,
    Tab(usize),
    PreviousTerminal,
    NextTerminal,
    Split(Direction),
    JoinSplits,
    Rename,
    Reconnect,
    Inspector,
    KeepOnTop,
    Minimize,
    FullScreen,
    TextBigger,
    TextSmaller,
    TextActualSize,
    Broadcast,
    QuickSelect,
}

type Slots = [Option<KeyBinding>; 2];
pub(crate) use cordis_desktop_core::keys::KeyBindings as Overrides;

struct Definition {
    title: &'static str,
    id: &'static str,
    command: Command,
    defaults: [&'static str; 2],
}

const fn command(
    title: &'static str,
    id: &'static str,
    command: Command,
    first: &'static str,
) -> Definition {
    Definition { title, id, command, defaults: [first, ""] }
}

use Command::*;

const GROUPS: &[(&str, &[Definition])] = &[
    (
        "Cordis",
        &[
            command("Settings…", "settings", Settings, "Cmd+,"),
            command("Quit Cordis", "quit", Quit, "Cmd+q"),
        ],
    ),
    (
        "File",
        &[
            command("Open Path…", "openPath", OpenPath, "Cmd+o"),
            command("New Tab", "newTab", NewTab, "Cmd+t"),
            command("Rename Tab", "renameTab", RenameTab, ""),
            command("Reopen Closed Tab", "restoreTab", ReopenTab, "Cmd+Shift+t"),
            command("Close Terminal", "closeTerminal", CloseTerminal, "Cmd+w"),
            command("Close Tab", "closeTab", CloseTab, "Cmd+Alt+w"),
            command("Close Window", "closeWindow", CloseWindow, "Cmd+Shift+w"),
        ],
    ),
    (
        "Edit",
        &[
            command("Copy", "copy", Copy, "Cmd+c"),
            command("Paste", "paste", Paste, "Cmd+v"),
            command("Find…", "find", Find, "Cmd+f"),
            command("Find Next", "findNext", FindNext, "Cmd+g"),
            command("Find Previous", "findPrevious", FindPrevious, "Cmd+Shift+g"),
            command("Copy Last Output", "copyLastOutput", CopyLastOutput, "Cmd+Shift+a"),
            command("Quick Select", "quickSelect", QuickSelect, "Cmd+Shift+space"),
        ],
    ),
    (
        "View",
        &[
            command("Command Palette…", "commandMenu", Palette, "Cmd+Shift+o"),
            command("Quick Switch…", "quickSwitch", QuickSwitch, "Cmd+p"),
            command("Toggle Tab Bar", "toggleTabBar", ToggleTabs, ""),
            command("Inspector", "inspector", Inspector, ""),
            command("Zen Mode", "zen", Zen, "Cmd+Shift+z"),
            command("Make Text Bigger", "textBigger", TextBigger, "Cmd+="),
            command("Make Text Smaller", "textSmaller", TextSmaller, "Cmd+-"),
            command("Actual Size", "textActualSize", TextActualSize, "Cmd+0"),
        ],
    ),
    (
        "Host",
        &[
            command("Change Host…", "changeHost", ChangeHost, "Cmd+Shift+h"),
            command("Connect via SSH…", "connectSsh", ConnectSsh, ""),
            command("Connect via Tunnel…", "connectTunnel", ConnectTunnel, ""),
            command("Manage Hosts…", "manageHosts", ManageHosts, ""),
        ],
    ),
    (
        "Terminal",
        &[
            command("New Terminal", "newTerminal", NewTerminal, "Cmd+n"),
            command("Rename Terminal", "renameTerminal", Rename, "Cmd+r"),
            command("Reconnect", "reconnect", Reconnect, ""),
            command("Previous Terminal", "previousTerminal", PreviousTerminal, "Cmd+Alt+up"),
            command("Next Terminal", "nextTerminal", NextTerminal, "Cmd+Alt+down"),
            command("Previous Prompt", "previousPrompt", PreviousPrompt, "Cmd+up"),
            command("Next Prompt", "nextPrompt", NextPrompt, "Cmd+down"),
            command("Split Left", "splitLeft", Split(Direction::Left), ""),
            command("Split Right", "splitRight", Split(Direction::Right), "Cmd+\\"),
            command("Split Up", "splitUp", Split(Direction::Up), ""),
            command("Split Down", "splitDown", Split(Direction::Down), "Cmd+Shift+\\"),
            command("Join All Splits", "joinGroups", JoinSplits, ""),
            command("Broadcast Input", "broadcastInput", Broadcast, "Cmd+Alt+i"),
        ],
    ),
    (
        "Window",
        &[
            Definition {
                defaults: ["Cmd+Alt+left", "Cmd+Shift+["],
                ..command("Previous Tab", "previousTab", PreviousTab, "")
            },
            Definition {
                defaults: ["Cmd+Alt+right", "Cmd+Shift+]"],
                ..command("Next Tab", "nextTab", NextTab, "")
            },
            command("Minimize", "minimize", Minimize, ""),
            command("Toggle Full Screen", "fullScreen", FullScreen, ""),
            command("Toggle Quick Terminal", "quickTerminal", QuickTerminal, "Ctrl+`"),
            command("Keep Window on Top", "alwaysOnTop", KeepOnTop, ""),
        ],
    ),
];

/// Tab N among the tabs the current host shows, as every Mac terminal
/// numbers its tabs. In no menu: the Window menu would only list numbers.
const TABS: &[Definition] = &[
    command("Tab 1", "switchTab1", Tab(0), "Cmd+1"),
    command("Tab 2", "switchTab2", Tab(1), "Cmd+2"),
    command("Tab 3", "switchTab3", Tab(2), "Cmd+3"),
    command("Tab 4", "switchTab4", Tab(3), "Cmd+4"),
    command("Tab 5", "switchTab5", Tab(4), "Cmd+5"),
    command("Tab 6", "switchTab6", Tab(5), "Cmd+6"),
    command("Tab 7", "switchTab7", Tab(6), "Cmd+7"),
    command("Tab 8", "switchTab8", Tab(7), "Cmd+8"),
    command("Tab 9", "switchTab9", Tab(8), "Cmd+9"),
];

/// Host N in the Host menu. Control joins Command so ⌘N stays the tab's.
const HOSTS: &[Definition] = &[
    command("Host 1", "switchHost1", Host(0), "Cmd+Ctrl+1"),
    command("Host 2", "switchHost2", Host(1), "Cmd+Ctrl+2"),
    command("Host 3", "switchHost3", Host(2), "Cmd+Ctrl+3"),
    command("Host 4", "switchHost4", Host(3), "Cmd+Ctrl+4"),
    command("Host 5", "switchHost5", Host(4), "Cmd+Ctrl+5"),
    command("Host 6", "switchHost6", Host(5), "Cmd+Ctrl+6"),
    command("Host 7", "switchHost7", Host(6), "Cmd+Ctrl+7"),
    command("Host 8", "switchHost8", Host(7), "Cmd+Ctrl+8"),
    command("Host 9", "switchHost9", Host(8), "Cmd+Ctrl+9"),
];

pub(crate) fn items() -> impl Iterator<Item = (&'static str, Command)> {
    GROUPS.iter().flat_map(|(_, items)| items.iter().map(|item| (item.title, item.command)))
}

/// A command's name as the menus and the palette list it.
/// The command the table knows by `id`, as a phone's menu names it.
pub(crate) fn by_id(id: &str) -> Option<Command> {
    definitions().find(|item| item.id == id).map(|item| item.command)
}

pub(crate) fn title(command: Command) -> &'static str {
    definitions().find(|item| item.command == command).map_or("", |item| item.title)
}

fn definitions() -> impl Iterator<Item = &'static Definition> {
    GROUPS.iter().flat_map(|(_, items)| items.iter()).chain(TABS).chain(HOSTS)
}

/// The menu a command is in, which Settings ▸ Key Bindings groups by; the
/// tab switches, in no menu, are Window's, and the host switches Host's.
pub(crate) fn group_of(id: &str) -> &'static str {
    if TABS.iter().any(|item| item.id == id) {
        return "Window";
    }
    GROUPS
        .iter()
        .find(|(_, items)| items.iter().any(|item| item.id == id))
        .map_or("Host", |(name, _)| name)
}

#[derive(Default)]
pub(crate) struct Bindings {
    overrides: Overrides,
    active: HashMap<KeyBinding, Command>,
}

impl Bindings {
    pub(crate) fn overrides(&self) -> &Overrides {
        &self.overrides
    }
    pub(crate) fn new(overrides: Overrides) -> Self {
        let mut bindings = Self { overrides, ..Self::default() };
        for item in definitions()
            .filter(|item| bindings.overrides.contains_key(item.id))
            .chain(definitions().filter(|item| !bindings.overrides.contains_key(item.id)))
        {
            if item.command == QuickTerminal {
                continue;
            }
            for chord in bindings.slots(item).into_iter().flatten() {
                bindings.active.entry(chord).or_insert(item.command);
            }
        }
        bindings
    }

    fn slots(&self, item: &Definition) -> Slots {
        self.overrides.get(item.id).cloned().unwrap_or_else(|| item.defaults.map(KeyBinding::parse))
    }

    pub(crate) fn lookup(&self, key: &Keystroke) -> Option<Command> {
        self.active.get(&key_binding(key)).copied()
    }

    pub(crate) fn global(&self) -> Slots {
        definitions()
            .find(|item| item.command == QuickTerminal)
            .map(|item| self.slots(item))
            .unwrap_or_default()
    }

    pub(crate) fn assigned(&self, id: &str, defaults: Slots) -> Slots {
        self.overrides.get(id).cloned().unwrap_or(defaults)
    }

    pub(crate) fn replace(&self, id: &str, slots: Slots, defaults: Slots) -> Overrides {
        let mut overrides = self.overrides.clone();
        if slots == defaults {
            overrides.remove(id);
        } else {
            overrides.insert(id.to_owned(), slots);
        }
        overrides
    }

    pub(crate) fn settings(&self) -> impl Iterator<Item = (&'static str, &'static str, Slots)> {
        definitions().map(|item| (item.id, item.title, self.slots(item)))
    }

    /// The chord the menu bar shows for `command`: its first that reaches
    /// it and that no offered plugin command holds (`menuShortcut`).
    pub(crate) fn menu_chord(&self, command: Command, taken: &[KeyBinding]) -> Option<KeyBinding> {
        let item = definitions().find(|item| item.command == command)?;
        self.slots(item)
            .into_iter()
            .flatten()
            .filter(|chord| command == QuickTerminal || self.active.get(chord) == Some(&command))
            .find(|chord| !taken.contains(chord))
    }

    pub(crate) fn label(&self, command: Command) -> String {
        definitions()
            .find(|item| item.command == command)
            .into_iter()
            .flat_map(|item| self.slots(item).into_iter().flatten())
            .filter(|chord| command == QuickTerminal || self.active.get(chord) == Some(&command))
            .map(|chord| chord.symbols())
            .collect::<Vec<_>>()
            .join("  ·  ")
    }

    pub(crate) fn editing(&self, id: &str, values: &[String]) -> Result<Overrides, String> {
        let item = definitions().find(|item| item.id == id).ok_or("Unknown command.")?;
        let slots = parse_slots(values)?;
        for chord in slots.iter().flatten() {
            if let Some(other) = definitions().find(|other| {
                other.command != item.command
                    && self.slots(other).iter().flatten().any(|binding| binding == chord)
            }) {
                return Err(format!("{} is already used for {}.", chord.symbols(), other.title));
            }
        }
        Ok(self.replace(id, slots, item.defaults.map(KeyBinding::parse)))
    }
}

pub(crate) fn key_binding(key: &Keystroke) -> KeyBinding {
    let flags = [
        (key.modifiers.control, KeyBinding::CONTROL),
        (key.modifiers.alt, KeyBinding::ALT),
        (key.modifiers.shift, KeyBinding::SHIFT),
        (key.modifiers.platform, KeyBinding::COMMAND),
    ];
    let mods = flags.into_iter().filter_map(|(on, bit)| on.then_some(bit)).sum();
    KeyBinding::new(&key.key, mods)
}

pub(crate) fn parse_slots(values: &[String]) -> Result<Slots, String> {
    let mut slots: Slots = [None, None];
    for (slot, value) in slots.iter_mut().zip(values) {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let chord = KeyBinding::parse(value).ok_or("Use a shortcut such as Cmd+Shift+k or F8.")?;
        *slot = Some(chord);
    }
    if slots[0].is_some() && slots[0] == slots[1] {
        return Err("The two shortcuts must be different.".into());
    }
    Ok(slots)
}

/// The app's actions, answered for the workspace window. The menu bar
/// itself is the window's to lay out (`Desktop::refresh_menu_bar`).
pub(crate) fn install(workspace: WindowHandle<Desktop>, cx: &mut App) {
    install_app_verbs(workspace, cx);
    let workspace_id = gpui::AnyWindowHandle::from(workspace).window_id();
    cx.on_action(move |command: &Command, cx| {
        if let Some(active) = cx.active_window()
            && active.window_id() != workspace_id
        {
            match command {
                Command::CloseTerminal | Command::CloseWindow => {
                    let _ = active.update(cx, |_, window, _| window.remove_window());
                    return;
                }
                Command::Settings | Command::Quit => {}
                _ => return,
            }
        }
        let _ = workspace.update(cx, |this, window, cx| this.perform(*command, window, cx));
    });
    cx.on_action(move |item: &PluginItem, cx| {
        let _ = workspace.update(cx, |this, _, cx| this.perform_plugin_item(item, cx));
    });
    install_edit(workspace, cx);
}

/// About, Help, and hiding: AppKit's own verbs on a Mac.
fn install_app_verbs(workspace: WindowHandle<Desktop>, cx: &mut App) {
    #[cfg(target_os = "macos")]
    cx.on_action(|_: &About, _| crate::platform::about());
    cx.on_action(move |_: &KeyboardShortcuts, cx| {
        use cordis_desktop_core::settings::{Route, Section};
        let _ = workspace.update(cx, |this, _, cx| {
            this.open_settings(Some(Route::default().choosing(Section::KeyBindings)), cx);
        });
    });
    #[cfg(target_os = "macos")]
    cx.on_action(|_: &HideApp, _| crate::platform::hide_app());
    #[cfg(not(target_os = "macos"))]
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
}

/// The Edit menu when no field has the keyboard: the terminal's selection
/// and the clipboard. A focused field answers every Edit verb itself.
fn install_edit(workspace: WindowHandle<Desktop>, cx: &mut App) {
    let workspace_id = gpui::AnyWindowHandle::from(workspace).window_id();
    let terminal = move |command: Command, cx: &mut App| {
        if cx.active_window().is_none_or(|active| active.window_id() == workspace_id) {
            let _ = workspace.update(cx, |this, window, cx| this.perform(command, window, cx));
        }
    };
    cx.on_action(move |_: &edit::Copy, cx| terminal(Command::Copy, cx));
    cx.on_action(move |_: &edit::Paste, cx| terminal(Command::Paste, cx));
    // Undo, Cut and Select All have no meaning for the terminal; with no
    // field to answer them, nothing does, and the menu shows them off.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_keep_two_slots_and_do_not_dispatch_a_cleared_default() {
        let bindings = Bindings::new(Overrides::new());
        assert_eq!(bindings.lookup(&Keystroke::parse("cmd-shift-t").unwrap()), Some(ReopenTab));
        assert!(bindings.editing("restoreTab", &["Cmd+w".into(), "".into()]).is_err());
        let overrides =
            bindings.editing("restoreTab", &["Ctrl+Alt+r".into(), "F8".into()]).unwrap();
        let bindings = Bindings::new(overrides);
        assert_eq!(bindings.lookup(&Keystroke::parse("cmd-shift-t").unwrap()), None);
        assert_eq!(bindings.lookup(&Keystroke::parse("ctrl-alt-r").unwrap()), Some(ReopenTab));
        assert_eq!(bindings.lookup(&Keystroke::parse("f8").unwrap()), Some(ReopenTab));
    }

    /// ⌘N is the tab, as in every Mac terminal; the host is ⌃⌘N, and
    /// nothing else holds either.
    #[test]
    fn command_digits_pick_a_tab_and_control_command_digits_a_host() {
        let bindings = Bindings::new(Overrides::new());
        assert_eq!(bindings.lookup(&Keystroke::parse("cmd-1").unwrap()), Some(Tab(0)));
        assert_eq!(bindings.lookup(&Keystroke::parse("cmd-9").unwrap()), Some(Tab(8)));
        assert_eq!(bindings.lookup(&Keystroke::parse("ctrl-cmd-1").unwrap()), Some(Host(0)));
        assert_eq!(bindings.lookup(&Keystroke::parse("ctrl-cmd-9").unwrap()), Some(Host(8)));
        assert_eq!(bindings.lookup(&Keystroke::parse("alt-1").unwrap()), None);
        assert_eq!(group_of("switchTab3"), "Window");
        assert_eq!(group_of("switchHost3"), "Host");
        let mut chords: Vec<_> =
            bindings.settings().flat_map(|(_, _, slots)| slots.into_iter().flatten()).collect();
        let count = chords.len();
        chords.sort_by_key(|chord| chord.symbols());
        chords.dedup();
        assert_eq!(chords.len(), count, "two commands share a default chord");
    }
}
