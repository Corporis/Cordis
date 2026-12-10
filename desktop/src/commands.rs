//! Workspace commands shared by the menu bar, keyboard, and command palette.

use std::collections::HashMap;
#[cfg(windows)]
use std::rc::Rc;

use cordis_desktop_core::keys::KeyBinding;
use cordis_desktop_core::split::Direction;
use cordis_ui_gpui::edit;
use gpui::{App, Keystroke, WindowHandle};
#[cfg(windows)]
use gpui::{Modifiers, PlatformKeyboardMapper};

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
    #[cfg(windows)]
    AppMenu,
    #[cfg(windows)]
    FocusStatus,
    #[cfg(windows)]
    FocusTabs,
    #[cfg(windows)]
    TerminalContextMenu,
    #[cfg(windows)]
    WindowMenu,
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
    /// A phone's sessions, kept running a while with the app away.
    KeepInBackground,
}

pub(crate) type Slots = [Option<KeyBinding>; 2];
pub(crate) use cordis_desktop_core::keys::KeyBindings as Overrides;

struct Definition {
    title: &'static str,
    id: &'static str,
    command: Command,
    defaults: [&'static str; 2],
}

impl Definition {
    fn default_slots(&self) -> Slots {
        self.defaults.map(|text| {
            let binding = KeyBinding::parse(text)?;
            #[cfg(windows)]
            let binding = windows_default(self.command, binding);
            Some(binding)
        })
    }
}

/// Windows reserves many Win chords. Use a second modifier so the
/// terminal still receives single-Control keys, including Ctrl+C and Ctrl+V.
#[cfg(windows)]
fn windows_default(command: Command, mut key: KeyBinding) -> KeyBinding {
    use KeyBinding as Key;
    if key.modifiers & Key::COMMAND == 0 {
        return key;
    }
    key.modifiers &= !Key::COMMAND;
    key.modifiers |= match command {
        Host(_) | Settings | OpenPath | ReopenTab | Split(Direction::Down) => {
            key.modifiers &= !Key::SHIFT;
            Key::CONTROL | Key::ALT
        }
        Tab(_) | Split(Direction::Right) => Key::ALT,
        FindNext | FindPrevious => Key::CONTROL | Key::ALT,
        PreviousTab | NextTab if key.modifiers & Key::SHIFT != 0 => {
            key.key = if command == PreviousTab { "pageup" } else { "pagedown" }.to_owned();
            key.modifiers &= !Key::SHIFT;
            Key::CONTROL
        }
        CloseWindow => {
            key.key = "f4".to_owned();
            Key::CONTROL | Key::SHIFT
        }
        TextBigger => {
            key.key = "plus".to_owned();
            Key::CONTROL
        }
        _ if key.modifiers & Key::ALT != 0 => Key::CONTROL,
        _ => Key::CONTROL | Key::SHIFT,
    };
    key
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
            #[cfg(windows)]
            command("Application Menu", "appMenu", AppMenu, "Alt+F10"),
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
            command("Keep in Background…", "keepInBackground", KeepInBackground, ""),
            #[cfg(windows)]
            command(
                "Terminal Context Menu",
                "terminalContextMenu",
                TerminalContextMenu,
                "Shift+F10",
            ),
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
            #[cfg(windows)]
            command("Open Window Menu", "windowMenu", WindowMenu, "Alt+space"),
            #[cfg(windows)]
            command("Focus Status Bar", "focusStatusBar", FocusStatus, "F6"),
            #[cfg(windows)]
            command("Focus Tab Bar", "focusTabBar", FocusTabs, "Shift+F6"),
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
    GROUPS
        .iter()
        .flat_map(|(_, items)| items.iter().map(|item| (item.title, item.command)))
        .filter(|(_, command)| offered(*command))
}

/// Whether this platform offers `command`: only a phone keeps its sessions
/// in the background, as only a phone suspends them.
fn offered(command: Command) -> bool {
    command != KeepInBackground || crate::platform::KEEPS_IN_BACKGROUND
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
    #[cfg(windows)]
    keyboard: Option<Rc<dyn PlatformKeyboardMapper>>,
}

impl Bindings {
    pub(crate) fn overrides(&self) -> &Overrides {
        &self.overrides
    }
    pub(crate) fn new(overrides: Overrides) -> Self {
        Self::build(
            overrides,
            #[cfg(windows)]
            None,
        )
    }

    pub(crate) fn for_app(
        overrides: Overrides,
        #[cfg_attr(not(windows), allow(unused_variables))] cx: &App,
    ) -> Self {
        #[cfg(windows)]
        return Self::build(overrides, Some(cx.keyboard_mapper().clone()));
        #[cfg(not(windows))]
        Self::new(overrides)
    }

    fn build(
        overrides: Overrides,
        #[cfg(windows)] keyboard: Option<Rc<dyn PlatformKeyboardMapper>>,
    ) -> Self {
        let mut bindings = Self {
            overrides,
            active: HashMap::new(),
            #[cfg(windows)]
            keyboard,
        };
        for item in definitions()
            .filter(|item| bindings.overrides.contains_key(item.id))
            .chain(definitions().filter(|item| !bindings.overrides.contains_key(item.id)))
        {
            if item.command == QuickTerminal {
                continue;
            }
            for chord in bindings.slots(item).into_iter().flatten() {
                let chord = bindings.effective_chord(&chord);
                bindings.active.entry(chord).or_insert(item.command);
            }
        }
        bindings
    }

    fn slots(&self, item: &Definition) -> Slots {
        self.overrides.get(item.id).cloned().unwrap_or_else(|| item.default_slots())
    }

    pub(crate) fn lookup(&self, key: &Keystroke) -> Option<Command> {
        self.active.get(&key_binding(key)).copied()
    }

    /// GPUI reports shifted punctuation and digits as the resulting character
    /// on Windows. Use its mapper to compare stored chords with that event.
    fn effective_chord(&self, chord: &KeyBinding) -> KeyBinding {
        #[cfg(windows)]
        if let Some(keyboard) = &self.keyboard {
            let key = if chord.key == "plus" { "+" } else { &chord.key };
            let flags = chord.modifiers;
            let keystroke = Keystroke {
                key: key.to_owned(),
                key_char: None,
                modifiers: Modifiers {
                    control: flags & KeyBinding::CONTROL != 0,
                    alt: flags & KeyBinding::ALT != 0,
                    shift: flags & KeyBinding::SHIFT != 0,
                    platform: flags & KeyBinding::COMMAND != 0,
                    ..Default::default()
                },
            };
            return key_binding(keyboard.map_key_equivalent(keystroke, false).inner());
        }
        chord.clone()
    }

    pub(crate) fn same_chord(&self, first: &KeyBinding, second: &KeyBinding) -> bool {
        first == second || self.effective_chord(first) == self.effective_chord(second)
    }

    fn receives(&self, command: Command, chord: &KeyBinding) -> bool {
        command == QuickTerminal || self.active.get(&self.effective_chord(chord)) == Some(&command)
    }

    #[cfg(windows)]
    pub(crate) fn active_slots(&self, command: Command) -> Slots {
        let Some(item) = definitions().find(|item| item.command == command) else {
            return Slots::default();
        };
        self.slots(item).map(|slot| {
            slot.filter(|key| self.active.get(&self.effective_chord(key)) == Some(&command))
        })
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
        definitions()
            .filter(|item| offered(item.command))
            .map(|item| (item.id, item.title, self.slots(item)))
    }

    /// The chord the menu bar shows for `command`: its first that reaches
    /// it and that no offered plugin command holds (`menuShortcut`).
    pub(crate) fn menu_chord(&self, command: Command, taken: &[KeyBinding]) -> Option<KeyBinding> {
        self.available_chord(command, |chord| !taken.iter().any(|key| self.same_chord(key, chord)))
    }

    pub(crate) fn available_chord(
        &self,
        command: Command,
        available: impl Fn(&KeyBinding) -> bool,
    ) -> Option<KeyBinding> {
        let item = definitions().find(|item| item.command == command)?;
        self.slots(item)
            .into_iter()
            .flatten()
            .filter(|chord| self.receives(command, chord))
            .find(available)
    }

    pub(crate) fn label(&self, command: Command) -> String {
        definitions()
            .find(|item| item.command == command)
            .into_iter()
            .flat_map(|item| self.slots(item).into_iter().flatten())
            .filter(|chord| self.receives(command, chord))
            .map(|chord| chord.symbols())
            .collect::<Vec<_>>()
            .join("  ·  ")
    }

    pub(crate) fn editing(&self, id: &str, values: &[String]) -> Result<Overrides, String> {
        let item = definitions().find(|item| item.id == id).ok_or("Unknown command.")?;
        let slots = self.parse_slots(values)?;
        for chord in slots.iter().flatten() {
            if let Some(other) = definitions().find(|other| {
                other.command != item.command
                    && self
                        .slots(other)
                        .iter()
                        .flatten()
                        .any(|binding| self.same_chord(binding, chord))
            }) {
                return Err(format!("{} is already used for {}.", chord.symbols(), other.title));
            }
        }
        Ok(self.replace(id, slots, item.default_slots()))
    }

    pub(crate) fn parse_slots(&self, values: &[String]) -> Result<Slots, String> {
        let mut slots: Slots = [None, None];
        for (slot, value) in slots.iter_mut().zip(values) {
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            let example = if cfg!(windows) { "Ctrl+Shift+k" } else { "Cmd+Shift+k" };
            let chord = KeyBinding::parse(value)
                .ok_or_else(|| format!("Use a shortcut such as {example} or F8."))?;
            *slot = Some(chord);
        }
        if let [Some(first), Some(second)] = &slots
            && self.same_chord(first, second)
        {
            return Err("The two shortcuts must be different.".into());
        }
        Ok(slots)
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
    #[cfg(windows)]
    cx.on_action(move |_: &About, cx| {
        use cordis_desktop_core::dialog::Dialog;
        let _ = workspace.update(cx, |this, _, cx| {
            let version = concat!("Version ", env!("CARGO_PKG_VERSION"));
            this.tell(Dialog::notice("About Cordis", version), cx);
        });
    });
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

    #[cfg(windows)]
    #[test]
    fn windows_matches_shifted_keys_and_checks_conflicts_in_the_current_layout() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            MAPVK_VK_TO_VSC, MapVirtualKeyW, ToUnicode, VK_SHIFT, VkKeyScanW,
        };

        // Read the chord Windows produces for this layout, independently of GPUI's
        // mapping of a stored shortcut.
        let mut state = [0; 256];
        state[usize::from(VK_SHIFT)] = 0x80;
        let mut text = [0; 8];
        // SAFETY: the call reads and writes only the local keyboard and text buffers.
        // Bit 2 keeps the layout's dead-key state untouched.
        let count = unsafe {
            let code = u16::try_from(VkKeyScanW(u16::from(b'0'))).unwrap();
            let key = u32::from(code & 0xFF);
            ToUnicode(
                key,
                MapVirtualKeyW(key, MAPVK_VK_TO_VSC),
                state.as_ptr(),
                text.as_mut_ptr(),
                text.len() as i32,
                4,
            )
        };
        assert_eq!(count, 1, "Shift and the zero key should produce one character");
        let typed = Keystroke {
            key: String::from_utf16(&text[..1]).unwrap(),
            modifiers: Modifiers::control(),
            key_char: None,
        };
        let recorded = key_binding(&typed);
        let platform = gpui_platform::current_platform(true);
        let keyboard = platform.keyboard_mapper();
        let defaults = Bindings::build(Overrides::new(), Some(keyboard.clone()));
        assert_eq!(defaults.lookup(&typed), Some(TextActualSize));
        assert_eq!(defaults.lookup(&Keystroke::parse("ctrl-+").unwrap()), Some(TextBigger));

        let extra = KeyBinding::parse("Ctrl+Shift+0");
        let overrides = Overrides::from([("restoreTab".into(), [extra.clone(), None])]);
        let bindings = Bindings::build(overrides, Some(keyboard));
        assert_eq!(bindings.lookup(&typed), Some(ReopenTab));
        assert_eq!(bindings.menu_chord(ReopenTab, &[]), extra);
        assert_eq!(bindings.menu_chord(TextActualSize, &[]), None);
        let duplicate = bindings.editing("newTab", &[recorded.label()]).unwrap_err();
        assert!(duplicate.contains("Reopen Closed Tab"), "{duplicate}");
        assert!(bindings.parse_slots(&["Ctrl+Shift+0".into(), recorded.label()]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_binds_f6_and_shift_f6_to_the_chrome() {
        let bindings = Bindings::new(Overrides::new());
        assert_eq!(bindings.lookup(&Keystroke::parse("f6").unwrap()), Some(FocusStatus));
        assert_eq!(bindings.menu_chord(FocusStatus, &[]).unwrap().symbols(), "F6");
        assert_eq!(bindings.lookup(&Keystroke::parse("shift-f6").unwrap()), Some(FocusTabs));
        assert_eq!(bindings.menu_chord(FocusTabs, &[]).unwrap().symbols(), "Shift+F6");
    }

    #[cfg(windows)]
    #[test]
    fn windows_binds_shift_f10_to_the_terminal_context_menu() {
        let bindings = Bindings::new(Overrides::new());
        assert_eq!(
            bindings.lookup(&Keystroke::parse("shift-f10").unwrap()),
            Some(TerminalContextMenu)
        );
        assert_eq!(bindings.menu_chord(TerminalContextMenu, &[]).unwrap().symbols(), "Shift+F10");
    }

    #[cfg(windows)]
    #[test]
    fn windows_binds_alt_space_to_the_window_menu() {
        let bindings = Bindings::new(Overrides::new());
        assert_eq!(bindings.lookup(&Keystroke::parse("alt-space").unwrap()), Some(WindowMenu));
    }

    #[test]
    fn shortcuts_keep_two_slots_and_do_not_dispatch_a_cleared_default() {
        let bindings = Bindings::new(Overrides::new());
        let reopen = if cfg!(windows) { "ctrl-alt-t" } else { "cmd-shift-t" };
        let close = if cfg!(windows) { "Ctrl+Shift+w" } else { "Cmd+w" };
        assert_eq!(bindings.lookup(&Keystroke::parse(reopen).unwrap()), Some(ReopenTab));
        assert!(bindings.editing("restoreTab", &[close.into(), "".into()]).is_err());
        let overrides =
            bindings.editing("restoreTab", &["Ctrl+Alt+r".into(), "F8".into()]).unwrap();
        let bindings = Bindings::new(overrides);
        assert_eq!(bindings.lookup(&Keystroke::parse(reopen).unwrap()), None);
        assert_eq!(bindings.lookup(&Keystroke::parse("ctrl-alt-r").unwrap()), Some(ReopenTab));
        assert_eq!(bindings.lookup(&Keystroke::parse("f8").unwrap()), Some(ReopenTab));
    }

    /// ⌘N is the tab, as in every Mac terminal; the host is ⌃⌘N, and
    /// nothing else holds either.
    #[test]
    fn command_digits_pick_a_tab_and_control_command_digits_a_host() {
        let bindings = Bindings::new(Overrides::new());
        let keys = if cfg!(windows) {
            [("alt-1", "ctrl-alt-1", 0), ("alt-9", "ctrl-alt-9", 8)]
        } else {
            [("cmd-1", "ctrl-cmd-1", 0), ("cmd-9", "ctrl-cmd-9", 8)]
        };
        for (tab, host, slot) in keys {
            assert_eq!(bindings.lookup(&Keystroke::parse(tab).unwrap()), Some(Tab(slot)));
            assert_eq!(bindings.lookup(&Keystroke::parse(host).unwrap()), Some(Host(slot)));
        }
        #[cfg(windows)]
        assert_eq!(
            bindings.menu_chord(Host(0), &[]).map(|chord| chord.symbols()).as_deref(),
            Some("Ctrl+Alt+1")
        );
        assert_eq!(bindings.lookup(&Keystroke::parse("ctrl-1").unwrap()), None);
        assert_eq!(group_of("switchTab3"), "Window");
        assert_eq!(group_of("switchHost3"), "Host");
        let mut chords: Vec<_> =
            bindings.settings().flat_map(|(_, _, slots)| slots.into_iter().flatten()).collect();
        let count = chords.len();
        chords.sort_by_key(|chord| chord.symbols());
        chords.dedup();
        assert_eq!(chords.len(), count, "two commands share a default chord");
    }

    #[test]
    fn host_hints_use_the_first_available_override_and_omit_disabled_shortcuts() {
        let first = KeyBinding::parse("F8").unwrap();
        let second = KeyBinding::parse("F9").unwrap();
        let bindings = Bindings::new(Overrides::from([
            ("switchHost1".into(), [Some(first.clone()), Some(second.clone())]),
            ("switchHost2".into(), [None, None]),
        ]));
        assert_eq!(bindings.available_chord(Host(0), |_| true), Some(first.clone()));
        assert_eq!(bindings.available_chord(Host(0), |chord| chord != &first), Some(second));
        assert_eq!(bindings.available_chord(Host(1), |_| true), None);
        assert_eq!(bindings.available_chord(Host(9), |_| true), None);
    }
}
