//! The menu bar: every item
//! sends a [`Command`] to the same dispatcher the keyboard and the palette
//! use, so the menus are not a second set of buttons. The Plugins menu has a
//! submenu per plugin with its panel and the commands its attachment offers
//! on the terminal in front.
//!
//! Titles follow the window (`TabSet.title(for:)`) and each item shows its
//! chord. GPUI draws a menu item's chord from its key map, so the chords go
//! there under a context no view declares: the menu shows them, and the
//! window's own key handling stays the only thing that answers them.

use std::rc::Rc;

use cordis_desktop_core::keys::KeyBinding;
use cordis_desktop_core::split::Direction;
#[cfg(windows)]
use cordis_desktop_core::tab_menu::Entry;
use cordis_ui_gpui::edit;
use gpui::{Action, App, KeyBindingContextPredicate, Menu, MenuItem, OsAction};
#[cfg(windows)]
use gpui::{Context, Window};

use crate::commands::{self, Command, HideApp, HideOthers, KeyboardShortcuts, PluginItem, ShowAll};
use crate::workspace::Desktop;

/// The key context the menu's chords are filed under. No view declares it.
const MENU_ONLY: &str = "CordisMenuBar";

/// What the menus' titles and items depend on.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct State {
    pub zen: bool,
    pub tab_bar: bool,
    pub on_top: bool,
    /// The terminal in front is on this machine: Reconnect is Restart.
    pub local: bool,
    /// The library's hosts, in ⌘1… order.
    pub hosts: Vec<String>,
    pub plugins: Vec<PluginMenu>,
}

/// One plugin's submenu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PluginMenu {
    pub id: String,
    pub name: String,
    /// Its panel's item (`Files…`), with the chord that opens it.
    pub panel: Option<(String, Option<KeyBinding>)>,
    /// What its attachment offers on the terminal in front: id, title, chord.
    pub commands: Vec<(String, String, Option<KeyBinding>)>,
}

/// What an item sends.
#[derive(Clone, Debug, PartialEq)]
enum Act {
    Command(Command),
    Plugin(PluginItem),
    Edit(Edit),
    App(AppVerb),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edit {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppVerb {
    About,
    Shortcuts,
    Hide,
    HideOthers,
    ShowAll,
}

#[derive(Clone, Debug, PartialEq)]
enum Spec {
    Item { title: String, act: Act, chord: Option<KeyBinding> },
    Submenu { title: String, items: Vec<Spec> },
    Services,
    Separator,
}

/// The whole bar, compared with what is installed before it is replaced.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MenuBar(Vec<(&'static str, Vec<Spec>)>);

/// `TabSet.title(for:)`: the name a command has in the window's state now.
pub(crate) fn title(command: Command, state: &State) -> String {
    match command {
        Command::Zen if state.zen => "Exit Zen Mode".into(),
        Command::ToggleTabs if state.tab_bar => "Hide Tab Bar".into(),
        Command::ToggleTabs => "Show Tab Bar".into(),
        Command::Reconnect if state.local => "Restart".into(),
        Command::KeepOnTop if state.on_top => "Stop Keeping Window on Top".into(),
        Command::Host(slot) => state.hosts.get(slot).cloned().unwrap_or_default(),
        _ => commands::title(command).into(),
    }
}

/// Builds the bar for `state`. `chord` names a command's chord.
pub(crate) fn build(state: &State, chord: &dyn Fn(Command) -> Option<KeyBinding>) -> MenuBar {
    let item = |command: Command| Spec::Item {
        title: title(command, state),
        act: Act::Command(command),
        chord: chord(command),
    };
    let items = |commands: &[Command]| commands.iter().map(|command| item(*command)).collect();
    use Command::*;
    let mut menus = vec![
        ("Cordis", app_menu(&item)),
        ("File", items(&[OpenPath, NewTab, RenameTab])).then_extend(
            Spec::Separator,
            items(&[CloseTerminal, CloseTab, CloseWindow, ReopenTab]),
        ),
        ("Edit", edit_menu(chord))
            .then_extend(Spec::Separator, items(&[Find, FindNext, FindPrevious]))
            .then_extend(Spec::Separator, items(&[CopyLastOutput, QuickSelect])),
        (
            "View",
            items(&[
                Palette,
                QuickSwitch,
                ToggleTabs,
                Inspector,
                #[cfg(windows)]
                FocusTabs,
                #[cfg(windows)]
                FocusStatus,
            ]),
        )
            .then_extend(Spec::Separator, items(&[TextBigger, TextSmaller, TextActualSize]))
            .then_extend(Spec::Separator, items(&[Zen])),
        ("Host", host_menu(state, &items)),
        ("Terminal", terminal_menu(&items)),
    ];
    if !state.plugins.is_empty() {
        menus.push(("Plugins", state.plugins.iter().map(plugin_menu).collect()));
    }
    menus.push(
        (
            "Window",
            items(&[
                Minimize,
                FullScreen,
                #[cfg(windows)]
                WindowMenu,
            ]),
        )
            .then_extend(Spec::Separator, items(&[QuickTerminal, KeepOnTop]))
            .then_extend(Spec::Separator, items(&[PreviousTab, NextTab])),
    );
    menus.push(("Help", vec![verb("Keyboard Shortcuts", AppVerb::Shortcuts, None)]));
    MenuBar(menus)
}

trait Extend {
    fn then_extend(self, separator: Spec, more: Vec<Spec>) -> Self;
}

impl Extend for (&'static str, Vec<Spec>) {
    fn then_extend(mut self, separator: Spec, more: Vec<Spec>) -> Self {
        self.1.push(separator);
        self.1.extend(more);
        self
    }
}

fn verb(title: &str, verb: AppVerb, chord: Option<&str>) -> Spec {
    Spec::Item {
        title: title.into(),
        act: Act::App(verb),
        chord: chord.and_then(KeyBinding::parse),
    }
}

/// About, Settings and Quit, plus AppKit's Services and hiding verbs.
fn app_menu(item: &dyn Fn(Command) -> Spec) -> Vec<Spec> {
    let mac = cfg!(target_os = "macos");
    let about = [verb("About Cordis", AppVerb::About, None), Spec::Separator];
    let mut menu: Vec<Spec> = about.into_iter().filter(|_| mac || cfg!(windows)).collect();
    menu.extend([item(Command::Settings), Spec::Separator]);
    if mac {
        menu.extend([
            Spec::Services,
            Spec::Separator,
            verb("Hide Cordis", AppVerb::Hide, Some("Cmd+h")),
            verb("Hide Others", AppVerb::HideOthers, Some("Cmd+Alt+h")),
            verb("Show All", AppVerb::ShowAll, None),
            Spec::Separator,
        ]);
    }
    menu.push(item(Command::Quit));
    menu
}

/// The text verbs. Copy and Paste keep the chords set for the terminal.
fn edit_menu(chord: &dyn Fn(Command) -> Option<KeyBinding>) -> Vec<Spec> {
    let entry = |title: &str, edit: Edit, key: Option<KeyBinding>| Spec::Item {
        title: title.into(),
        act: Act::Edit(edit),
        chord: key,
    };
    let modifier = if cfg!(windows) { "Ctrl" } else { "Cmd" };
    let shortcut = |key| KeyBinding::parse(&format!("{modifier}+{key}"));
    let redo = if cfg!(windows) { "y" } else { "Shift+z" };
    vec![
        entry("Undo", Edit::Undo, shortcut("z")),
        entry("Redo", Edit::Redo, shortcut(redo)),
        Spec::Separator,
        entry("Cut", Edit::Cut, shortcut("x")),
        entry("Copy", Edit::Copy, chord(Command::Copy)),
        entry("Paste", Edit::Paste, chord(Command::Paste)),
        entry("Select All", Edit::SelectAll, shortcut("a")),
    ]
}

/// Change and Manage, then a switch per listed host, under its name.
fn host_menu(state: &State, items: &dyn Fn(&[Command]) -> Vec<Spec>) -> Vec<Spec> {
    let mut menu = items(&[
        Command::ChangeHost,
        Command::ConnectSsh,
        Command::ConnectTunnel,
        Command::ManageHosts,
    ]);
    let switches: Vec<Command> = (0..state.hosts.len().min(9)).map(Command::Host).collect();
    if !switches.is_empty() {
        menu.push(Spec::Separator);
        menu.extend(items(&switches));
    }
    menu
}

fn terminal_menu(items: &dyn Fn(&[Command]) -> Vec<Spec>) -> Vec<Spec> {
    use Command::*;
    let mut menu = items(&[NewTerminal, Rename, Reconnect]);
    #[cfg(windows)]
    menu.extend(items(&[TerminalContextMenu]));
    menu.push(Spec::Separator);
    menu.extend(items(&[PreviousTerminal, NextTerminal]));
    menu.extend(items(&[PreviousPrompt, NextPrompt]));
    menu.push(Spec::Separator);
    let splits = [Direction::Left, Direction::Right, Direction::Up, Direction::Down].map(Split);
    menu.extend(items(&splits));
    menu.extend(items(&[JoinSplits]));
    menu.push(Spec::Separator);
    menu.extend(items(&[Broadcast]));
    menu
}

/// The plugin's panel, then its commands: its submenu of the Plugins menu.
fn plugin_menu(plugin: &PluginMenu) -> Spec {
    let item = |title: &str, command: Option<String>, chord: Option<KeyBinding>| Spec::Item {
        title: title.into(),
        act: Act::Plugin(PluginItem { plugin: plugin.id.clone(), command }),
        chord,
    };
    let mut items: Vec<Spec> =
        plugin.panel.iter().map(|(title, chord)| item(title, None, chord.clone())).collect();
    if !items.is_empty() && !plugin.commands.is_empty() {
        items.push(Spec::Separator);
    }
    items.extend(
        plugin
            .commands
            .iter()
            .map(|(id, title, chord)| item(title, Some(id.clone()), chord.clone())),
    );
    Spec::Submenu { title: plugin.name.clone(), items }
}

impl Act {
    fn action(&self) -> Box<dyn Action> {
        match self {
            Act::Command(command) => Box::new(*command),
            Act::Plugin(item) => Box::new(item.clone()),
            Act::Edit(Edit::Undo) => Box::new(edit::Undo),
            Act::Edit(Edit::Redo) => Box::new(edit::Redo),
            Act::Edit(Edit::Cut) => Box::new(edit::Cut),
            Act::Edit(Edit::Copy) => Box::new(edit::Copy),
            Act::Edit(Edit::Paste) => Box::new(edit::Paste),
            Act::Edit(Edit::SelectAll) => Box::new(edit::SelectAll),
            Act::App(AppVerb::About) => Box::new(commands::About),
            Act::App(AppVerb::Shortcuts) => Box::new(KeyboardShortcuts),
            Act::App(AppVerb::Hide) => Box::new(HideApp),
            Act::App(AppVerb::HideOthers) => Box::new(HideOthers),
            Act::App(AppVerb::ShowAll) => Box::new(ShowAll),
        }
    }

    /// The standard selector, so a native view in front (a plugin's page)
    /// answers the text verbs as it would in any Mac app.
    fn os_action(&self) -> Option<OsAction> {
        match self {
            Act::Edit(Edit::Undo) => Some(OsAction::Undo),
            Act::Edit(Edit::Redo) => Some(OsAction::Redo),
            Act::Edit(Edit::Cut) => Some(OsAction::Cut),
            Act::Edit(Edit::Copy) => Some(OsAction::Copy),
            Act::Edit(Edit::Paste) => Some(OsAction::Paste),
            Act::Edit(Edit::SelectAll) => Some(OsAction::SelectAll),
            _ => None,
        }
    }
}

impl MenuBar {
    /// Installs the bar and the chords it shows.
    pub(crate) fn install(&self, cx: &mut App) -> Result<(), String> {
        let context = KeyBindingContextPredicate::parse(MENU_ONLY)
            .map_err(|error| format!("menu chords: {error}"))?;
        let context = Rc::new(context);
        let mut chords = Vec::new();
        for spec in self.0.iter().flat_map(|(_, items)| items.iter()).flat_map(flatten) {
            if let Spec::Item { act, chord: Some(chord), .. } = spec {
                let text = keystroke(chord);
                let binding = gpui::KeyBinding::load(
                    &text,
                    act.action(),
                    Some(context.clone()),
                    false,
                    None,
                    cx,
                )
                .map_err(|error| format!("menu chord {text}: {error}"))?;
                chords.push(binding);
            }
        }
        cx.clear_key_bindings();
        cx.bind_keys(chords);
        cx.set_menus(
            self.0.iter().map(|(name, items)| Menu::new(*name).items(items.iter().map(menu_item))),
        );
        Ok(())
    }

    #[cfg(windows)]
    fn popup(&self, enabled: impl Fn(&Act) -> bool) -> (Vec<Entry>, Vec<Act>) {
        let mut actions = Vec::new();
        let entries = self
            .0
            .iter()
            .map(|(title, items)| Entry::Submenu {
                title: (*title).to_owned(),
                entries: items
                    .iter()
                    .filter_map(|item| popup_entry(item, &enabled, &mut actions))
                    .collect(),
            })
            .collect();
        (entries, actions)
    }
}

#[cfg(windows)]
fn popup_entry(
    spec: &Spec,
    enabled: &impl Fn(&Act) -> bool,
    actions: &mut Vec<Act>,
) -> Option<Entry> {
    Some(match spec {
        Spec::Item { title, act, chord } => {
            let choice = actions.len();
            actions.push(act.clone());
            let mut title = title.replace(['\t', '\r', '\n'], " ");
            if let Some(chord) = chord {
                title.push('\t');
                title.push_str(&chord.symbols());
            }
            Entry::Item { title, enabled: enabled(act), checked: false, choice }
        }
        Spec::Submenu { title, items } => Entry::Submenu {
            title: title.clone(),
            entries: items.iter().filter_map(|item| popup_entry(item, enabled, actions)).collect(),
        },
        Spec::Separator => Entry::Separator,
        Spec::Services => return None,
    })
}

fn flatten(spec: &Spec) -> Vec<&Spec> {
    match spec {
        Spec::Submenu { items, .. } => items.iter().flat_map(flatten).collect(),
        other => vec![other],
    }
}

fn menu_item(spec: &Spec) -> MenuItem {
    match spec {
        Spec::Item { title, act, .. } => MenuItem::Action {
            name: title.clone().into(),
            action: act.action(),
            os_action: act.os_action(),
            checked: false,
            disabled: false,
        },
        Spec::Submenu { title, items } => {
            MenuItem::submenu(Menu::new(title.clone()).items(items.iter().map(menu_item)))
        }
        Spec::Services => MenuItem::os_submenu("Services", gpui::SystemMenuType::Services),
        Spec::Separator => MenuItem::separator(),
    }
}

/// A chord as GPUI's key map writes it: `ctrl-alt-shift-cmd-k`.
fn keystroke(chord: &KeyBinding) -> String {
    let mut text = String::new();
    for (bit, name) in [
        (KeyBinding::CONTROL, "ctrl-"),
        (KeyBinding::ALT, "alt-"),
        (KeyBinding::SHIFT, "shift-"),
        (KeyBinding::COMMAND, "cmd-"),
    ] {
        if chord.modifiers & bit != 0 {
            text.push_str(name);
        }
    }
    text.push_str(if chord.key == "plus" { "+" } else { &chord.key });
    text
}

/// `localizedCapitalized`: each word starts with a capital.
fn capitalized(name: &str) -> String {
    name.split(' ')
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Desktop {
    #[cfg(windows)]
    pub(crate) fn open_application_menu(&self, window: &mut Window, cx: &mut Context<Self>) {
        use cordis_ui::{Chrome, Rect};

        let Some(bar) = &self.menu_bar else { return };
        let reserve = self.chrome.read(cx).workspace.leading_reserve;
        let button = Rect { x: 0.0, y: 0.0, width: reserve, height: Chrome::TAB };
        let Some(anchor) = crate::platform::MenuAnchor::on_button(window, button, false) else {
            return;
        };
        let (entries, actions) = bar.popup(|act| match act {
            Act::Command(Command::WindowMenu) => !window.is_fullscreen(),
            Act::Edit(Edit::Undo | Edit::Redo | Edit::Cut | Edit::SelectAll) => {
                window.is_action_available(act.action().as_ref(), cx)
            }
            _ => true,
        });
        // The native menu has its own message loop. Wait until GPUI's event ends.
        cx.spawn_in(window, async move |this, cx| {
            let Some(action) = anchor.show(&entries).and_then(|choice| actions.get(choice)) else {
                return;
            };
            let _ = this.update_in(cx, |_, window, cx| window.dispatch_action(action.action(), cx));
        })
        .detach();
    }

    /// What the menus depend on, from where things stand.
    pub(crate) fn menu_state(&self, cx: &App) -> State {
        let workspace = &self.chrome.read(cx).workspace;
        let local = self.shown().and_then(|id| self.terminals.host(id))
            == Some(cordis_desktop_core::hosts::LOCAL_ID);
        State {
            zen: workspace.zen,
            tab_bar: workspace.tab_bar && !workspace.zen,
            on_top: cordis_desktop_core::quick::Preferences::load().always_on_top,
            local,
            hosts: self.hosts.iter().map(cordis_desktop_core::hosts::Host::display_name).collect(),
            plugins: self.plugin_menus(),
        }
    }

    /// Each enabled plugin with a panel: its panel's item, then what its
    /// attachment offers on the terminal in front.
    fn plugin_menus(&self) -> Vec<PluginMenu> {
        let shortcuts: Vec<crate::plugin_host::PluginShortcut> = self.plugin_shortcuts();
        let chord = |id: &str| {
            let defaults = shortcuts
                .iter()
                .find(|shortcut| shortcut.id == id)
                .map_or([None, None], |shortcut| shortcut.defaults.clone());
            self.bindings.assigned(id, defaults).into_iter().flatten().next()
        };
        // Nothing to offer a plugin's items to without a terminal in front.
        let Some(shown) = self.shown() else { return Vec::new() };
        let offers = self.command_offers(shown);
        self.plugins
            .registry
            .plugins()
            .iter()
            .filter(|plugin| self.plugins.is_enabled(&plugin.metadata().id))
            .filter_map(|plugin| {
                let accessory = plugin.accessory()?;
                let metadata = plugin.metadata();
                let launch = chord(&format!("plugin.{}.launch", metadata.id));
                let commands = offers
                    .iter()
                    .filter(|offer| offer.plugin == metadata.id)
                    .map(|offer| {
                        let id = format!("plugin.{}.command.{}", metadata.id, offer.id);
                        (offer.id.clone(), offer.title.clone(), chord(&id))
                    })
                    .collect();
                Some(PluginMenu {
                    panel: Some((format!("{}…", capitalized(&accessory.name)), launch)),
                    commands,
                    id: metadata.id,
                    name: metadata.name,
                })
            })
            .collect()
    }

    /// The bar for where things stand, installed when it changed.
    pub(crate) fn refresh_menu_bar(&mut self, cx: &mut App) {
        let state = self.menu_state(cx);
        let taken: Vec<KeyBinding> = state
            .plugins
            .iter()
            .flat_map(|plugin| plugin.commands.iter().filter_map(|(_, _, chord)| chord.clone()))
            .collect();
        let bar = build(&state, &|command| self.bindings.menu_chord(command, &taken));
        if self.menu_bar.as_ref() == Some(&bar) {
            return;
        }
        match bar.install(cx) {
            Ok(()) => {
                #[cfg(target_os = "macos")]
                crate::platform::add_character_palette();
                self.menu_bar = Some(bar);
            }
            Err(error) => eprintln!("cordis-desktop: menu bar: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(bar: &MenuBar, menu: &str) -> Vec<String> {
        let (_, items) = bar.0.iter().find(|(name, _)| *name == menu).expect(menu);
        items
            .iter()
            .map(|spec| match spec {
                Spec::Item { title, chord, .. } => match chord {
                    Some(chord) => format!("{title} {}", chord.label()),
                    None => title.clone(),
                },
                Spec::Submenu { title, items } => format!("{title} ▸ {}", items.len()),
                Spec::Services => "Services".into(),
                Spec::Separator => "—".into(),
            })
            .collect()
    }

    fn defaults() -> commands::Bindings {
        commands::Bindings::new(commands::Overrides::new())
    }

    #[test]
    fn the_menus_show_the_commands_with_the_platform_chords() {
        let bindings = defaults();
        let state = State {
            tab_bar: true,
            local: true,
            hosts: vec!["localhost".into()],
            ..State::default()
        };
        let bar = build(&state, &|command| bindings.menu_chord(command, &[]));
        let file = if cfg!(windows) {
            [
                "Open Path… Ctrl+Alt+o",
                "New Tab Ctrl+Shift+t",
                "Rename Tab",
                "—",
                "Close Terminal Ctrl+Shift+w",
                "Close Tab Ctrl+Alt+w",
                "Close Window Ctrl+Shift+f4",
                "Reopen Closed Tab Ctrl+Alt+t",
            ]
        } else {
            [
                "Open Path… Cmd+o",
                "New Tab Cmd+t",
                "Rename Tab",
                "—",
                "Close Terminal Cmd+w",
                "Close Tab Alt+Cmd+w",
                "Close Window Shift+Cmd+w",
                "Reopen Closed Tab Shift+Cmd+t",
            ]
        };
        assert_eq!(titles(&bar, "File"), file);
        let (copy, paste, host) = if cfg!(windows) {
            ("Copy Ctrl+Shift+c", "Paste Ctrl+Shift+v", "localhost Ctrl+Alt+1")
        } else {
            ("Copy Cmd+c", "Paste Cmd+v", "localhost Ctrl+Cmd+1")
        };
        let edit = if cfg!(windows) {
            ["Undo Ctrl+z", "Redo Ctrl+y", "—", "Cut Ctrl+x", copy, paste, "Select All Ctrl+a"]
        } else {
            ["Undo Cmd+z", "Redo Shift+Cmd+z", "—", "Cut Cmd+x", copy, paste, "Select All Cmd+a"]
        };
        let terminal_edits = if cfg!(windows) {
            [
                "—",
                "Find… Ctrl+Shift+f",
                "Find Next Ctrl+Alt+g",
                "Find Previous Ctrl+Alt+Shift+g",
                "—",
                "Copy Last Output Ctrl+Shift+a",
                "Quick Select Ctrl+Shift+space",
            ]
        } else {
            [
                "—",
                "Find… Cmd+f",
                "Find Next Cmd+g",
                "Find Previous Shift+Cmd+g",
                "—",
                "Copy Last Output Shift+Cmd+a",
                "Quick Select Shift+Cmd+space",
            ]
        };
        assert_eq!(titles(&bar, "Edit"), [edit, terminal_edits].concat());
        let (zoom, broadcast) = if cfg!(windows) {
            (
                [
                    "Make Text Bigger Ctrl+plus",
                    "Make Text Smaller Ctrl+Shift+-",
                    "Actual Size Ctrl+Shift+0",
                ],
                "Broadcast Input Ctrl+Alt+i",
            )
        } else {
            (
                ["Make Text Bigger Cmd+=", "Make Text Smaller Cmd+-", "Actual Size Cmd+0"],
                "Broadcast Input Alt+Cmd+i",
            )
        };
        let view = titles(&bar, "View");
        for item in zoom {
            assert!(view.contains(&item.to_owned()), "{item} in {view:?}");
        }
        assert!(titles(&bar, "Terminal").contains(&broadcast.to_owned()));
        assert_eq!(
            &titles(&bar, "Host")[1..],
            ["Connect via SSH…", "Connect via Tunnel…", "Manage Hosts…", "—", host]
        );
        assert!(titles(&bar, "Terminal").contains(&"Restart".to_owned()));
        assert!(titles(&bar, "View").contains(&"Hide Tab Bar".to_owned()));
        assert!(titles(&bar, "Window").contains(&"Keep Window on Top".to_owned()));
        assert!(!bar.0.iter().any(|(name, _)| *name == "Plugins"));
        if cfg!(target_os = "macos") {
            let app = titles(&bar, "Cordis");
            assert!(app.contains(&"Hide Cordis Cmd+h".to_owned()));
            assert!(app.contains(&"Hide Others Alt+Cmd+h".to_owned()));
            assert!(app.contains(&"Show All".to_owned()));
        }
    }

    #[test]
    fn titles_follow_the_window() {
        let state = State { zen: true, on_top: true, ..State::default() };
        assert_eq!(title(Command::Zen, &state), "Exit Zen Mode");
        assert_eq!(title(Command::ToggleTabs, &state), "Show Tab Bar");
        assert_eq!(title(Command::KeepOnTop, &state), "Stop Keeping Window on Top");
        assert_eq!(title(Command::Reconnect, &state), "Reconnect");
    }

    #[cfg(windows)]
    #[test]
    fn the_native_menu_answers_with_the_same_actions_and_windows_chords() {
        let bindings = defaults();
        let state = State {
            plugins: vec![PluginMenu {
                id: "files".into(),
                name: "Files".into(),
                panel: Some(("Files…".into(), None)),
                commands: vec![("refresh".into(), "Refresh".into(), None)],
            }],
            ..State::default()
        };
        let bar = build(&state, &|command| bindings.menu_chord(command, &[]));
        let (entries, actions) = bar.popup(|action| *action != Act::Edit(Edit::Undo));
        let submenu = |entries: &[Entry], name: &str| {
            entries
                .iter()
                .find_map(|entry| match entry {
                    Entry::Submenu { title, entries } if title == name => Some(entries.clone()),
                    _ => None,
                })
                .unwrap()
        };
        let file = submenu(&entries, "File");
        assert!(file.iter().any(|entry| matches!(entry, Entry::Item { title, choice, enabled: true, .. }
            if title == "New Tab\tCtrl+Shift+T" && actions[*choice] == Act::Command(Command::NewTab))));
        let view = submenu(&entries, "View");
        assert!(view.iter().any(|entry| matches!(entry, Entry::Item { title, choice, enabled: true, .. }
            if title == "Make Text Bigger\tCtrl++" && actions[*choice] == Act::Command(Command::TextBigger))));
        let edit = submenu(&entries, "Edit");
        assert!(
            matches!(&edit[0], Entry::Item { title, enabled: false, .. } if title == "Undo\tCtrl+Z")
        );
        let files = submenu(&submenu(&entries, "Plugins"), "Files");
        assert!(matches!(&files[2], Entry::Item { choice, .. }
            if matches!(&actions[*choice], Act::Plugin(item) if item.plugin == "files" && item.command.as_deref() == Some("refresh"))));
        let help = submenu(&entries, "Help");
        assert!(matches!(&help[0], Entry::Item { choice, .. }
            if actions[*choice] == Act::App(AppVerb::Shortcuts)));
        assert_eq!(
            bindings.lookup(&gpui::Keystroke::parse("alt-f10").unwrap()),
            Some(Command::AppMenu)
        );
    }

    /// A plugin's submenu: its panel, then its commands, each with its chord.
    /// A chord a plugin command holds leaves the built-in item it shadows.
    #[test]
    fn a_plugin_has_a_submenu_and_its_chord_leaves_the_built_in() {
        let bindings = defaults();
        let detach = KeyBinding::parse("Cmd+d");
        let state = State {
            plugins: vec![PluginMenu {
                id: "tmux".into(),
                name: "tmux".into(),
                panel: Some(("Sessions…".into(), None)),
                commands: vec![("detach".into(), "Detach".into(), detach.clone())],
            }],
            ..State::default()
        };
        let bar = build(&state, &|command| bindings.menu_chord(command, &[]));
        let (_, plugins) = bar.0.iter().find(|(name, _)| *name == "Plugins").expect("plugins");
        let Spec::Submenu { title, items } = &plugins[0] else { panic!("{plugins:?}") };
        assert_eq!(title, "tmux");
        assert_eq!(items.len(), 3);
        assert!(matches!(&items[2], Spec::Item { chord, .. } if *chord == detach));
        let taken =
            [KeyBinding::parse(if cfg!(windows) { "Ctrl+Shift+t" } else { "Cmd+t" }).unwrap()];
        assert_eq!(bindings.menu_chord(Command::NewTab, &taken), None);
    }

    #[test]
    fn chords_are_written_as_gpui_reads_them() {
        let chord = |text| keystroke(&KeyBinding::parse(text).unwrap());
        assert_eq!(chord("Cmd+Shift+\\"), "shift-cmd-\\");
        assert_eq!(chord("Ctrl+`"), "ctrl-`");
        assert_eq!(chord("Cmd+Alt+left"), "alt-cmd-left");
        assert_eq!(chord("Cmd+plus"), "cmd-+");
        assert_eq!(capitalized("files browser"), "Files Browser");
    }
}
