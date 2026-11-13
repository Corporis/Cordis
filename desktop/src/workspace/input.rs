//! Keys, commands and the palette: what the person asks of the window.

use gpui::{Context, KeyDownEvent, Keystroke, Window, prelude::*};
use tether_desktop::keys::{self, Stroke};
use tether_desktop::settings::Route;
use tether_desktop::workspaces::WorkspaceId;
use tether_ffi::TerminalInput;

use super::Desktop;
use super::window::keep_open;
use crate::commands::Command;
use crate::palette::{self, Palette, Pick};
use crate::pane::Pane;
use crate::platform;

impl Desktop {
    pub(crate) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A field in the chrome has the keyboard: a chip being renamed.
        if !self.focus.is_focused(window) {
            return;
        }
        let keystroke = &event.keystroke;
        if keystroke.key == "escape" && self.escape(cx) {
            cx.stop_propagation();
            return;
        }
        if self.plugin_key(keystroke, cx) {
            cx.stop_propagation();
            self.sync(cx);
            return;
        }
        if let Some(command) = self.bindings.lookup(keystroke) {
            self.perform(command, window, cx);
            cx.stop_propagation();
            return;
        }
        if keystroke.modifiers.platform {
            return;
        }
        if let Some(input) = keys::input(stroke(keystroke)) {
            self.send(input);
            cx.stop_propagation();
        }
    }

    /// Escape closes the plugin's popup, or else the host picker. `false`
    /// when neither was open.
    fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dismiss_plugin_popup(cx) {
            return true;
        }
        if !self.chrome.read(cx).host_open {
            return false;
        }
        self.chrome.update(cx, |view, cx| view.close_host_picker(cx));
        true
    }

    /// An offered plugin command gets its chord before the window's own.
    fn plugin_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let binding = crate::commands::key_binding(keystroke);
        if !binding.valid() {
            return false;
        }
        let Some((plugin, command)) = self.plugin_chord(self.shown(), &binding) else {
            return false;
        };
        if let Some(command) = command {
            if let Some(pane) = self.shown() {
                self.run_plugin_command(pane, &plugin, &command);
            }
        } else {
            self.show_plugin(&plugin, cx);
        }
        true
    }

    pub(crate) fn perform(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use Command::*;
        // A close closes what is open over the terminal first (`hasSomethingToClose`).
        if matches!(command, CloseTerminal | CloseTab) && self.close_overlay(window, cx) {
            self.sync(cx);
            return;
        }
        if self.palette.is_some() && !matches!(command, Palette | QuickSwitch) {
            self.close_palette(window, cx);
        }
        match command {
            NewTab | ReopenTab | NewTerminal | CloseTerminal | CloseTab | Split(_) | JoinSplits
            | Rename | RenameTab | Reconnect => self.perform_terminal(command, window, cx),
            PreviousTerminal | NextTerminal | PreviousTab | NextTab => self.perform_cycle(command),
            Paste | Copy => self.perform_clipboard(command, cx),
            Settings | ManageHosts | ChangeHost | Host(_) | Palette | QuickSwitch
            | QuickTerminal | OpenPath | TakeOver => self.perform_chrome(command, window, cx),
            Zen | ToggleTabs | Inspector | KeepOnTop | CloseWindow | Quit | Minimize
            | FullScreen => self.perform_window(command, window, cx),
        }
        self.sync(cx);
    }

    /// The palette or the host picker, closed. `false` when neither was open.
    fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.palette.is_some() {
            self.close_palette(window, cx);
            return true;
        }
        if !self.chrome.read(cx).host_open {
            return false;
        }
        self.chrome.update(cx, |view, cx| view.close_host_picker(cx));
        window.focus(&self.focus, cx);
        true
    }

    /// A plugin's item in the Plugins menu, on the terminal in front.
    pub(crate) fn perform_plugin_item(
        &mut self,
        item: &crate::commands::PluginItem,
        cx: &mut Context<Self>,
    ) {
        match (&item.command, self.shown()) {
            (Some(command), Some(pane)) => self.run_plugin_command(pane, &item.plugin, command),
            (Some(_), None) => {}
            (None, _) => self.show_plugin(&item.plugin, cx),
        }
        self.sync(cx);
    }

    /// The tab of the terminal on screen.
    fn shown_page(&self) -> Option<WorkspaceId> {
        self.shown().and_then(|id| self.workspaces.containing(id)).map(|page| page.id)
    }

    /// Terminals and tabs opening, closing, splitting and being renamed.
    fn perform_terminal(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        use Command::*;
        match command {
            NewTab => self.open(None, window, cx),
            ReopenTab => self.reopen_tab(window, cx),
            NewTerminal => self.open(self.shown_page(), window, cx),
            CloseTerminal => {
                if let Some(id) = self.shown() {
                    self.request_close(id, window, cx);
                }
            }
            CloseTab => {
                if let Some(page) = self.shown_page() {
                    self.request_close_tab(page, window, cx);
                }
            }
            Split(direction) => self.split(direction, window, cx),
            JoinSplits => {
                if let Some(page) = self.shown_page() {
                    self.workspaces = self.workspaces.joining(page);
                }
            }
            Rename => {
                if let Some(id) = self.shown() {
                    self.begin_rename(id, window, cx);
                }
            }
            RenameTab => {
                if let Some(page) = self.shown_page() {
                    self.begin_rename_tab(page, window, cx);
                }
            }
            Reconnect => self.reconnect(window, cx),
            _ => {}
        }
    }

    fn perform_cycle(&mut self, command: Command) {
        use Command::*;
        match command {
            PreviousTerminal => self.workspaces = self.workspaces.cycling_terminal(false),
            NextTerminal => self.workspaces = self.workspaces.cycling_terminal(true),
            PreviousTab => self.cycle_tab(false),
            NextTab => self.cycle_tab(true),
            _ => {}
        }
    }

    fn perform_clipboard(&mut self, command: Command, cx: &mut Context<Self>) {
        match command {
            Command::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.send(TerminalInput::Paste { text });
                }
            }
            Command::Copy => {
                if let Some(text) =
                    self.shown().and_then(|id| self.panes.get(&id)).and_then(Pane::copy)
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
            }
            _ => {}
        }
    }

    /// Settings, hosts, the palette and the quick terminal.
    fn perform_chrome(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        use Command::*;
        match command {
            Settings => self.open_settings(None, cx),
            ManageHosts => self.open_settings(Some(Route::showing(None)), cx),
            ChangeHost => self.chrome.update(cx, |view, cx| {
                view.workspace.zen = false;
                view.open_host_picker(window, cx);
            }),
            Host(index) => {
                if let Some(host) = self.hosts.get(index).map(|host| host.id.clone()) {
                    self.chrome.update(cx, |view, cx| {
                        view.host_open = false;
                        view.picker = tether_ui::Picker::default();
                        cx.notify();
                    });
                    window.focus(&self.focus, cx);
                    self.choose_host(&host, window, cx);
                }
            }
            Palette | QuickSwitch => self.open_palette(command == QuickSwitch, window, cx),
            QuickTerminal => platform::toggle_quick_terminal(),
            OpenPath => self.ask_open_path(window, cx),
            // This workspace, sent to a nearby device (`offerTakeOver`).
            TakeOver => self.send_handoff(cx),
            _ => {}
        }
    }

    /// The window itself: Zen, the tab bar, closing, quitting, its size.
    fn perform_window(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        use Command::*;
        match command {
            Zen | ToggleTabs => self.chrome.update(cx, |view, cx| {
                if command == Zen {
                    view.workspace.zen = !view.workspace.zen;
                } else {
                    view.workspace.tab_bar = !view.workspace.tab_bar;
                }
                view.host_open = false;
                cx.notify();
            }),
            CloseWindow => {
                let desktop = cx.entity().downgrade();
                if keep_open(desktop, window, cx) {
                    window.remove_window();
                }
            }
            Quit => self.request_quit(window, cx),
            Minimize => window.minimize_window(),
            FullScreen => window.toggle_fullscreen(),
            Inspector => self.toggle_docked_inspector(cx),
            KeepOnTop => self.toggle_on_top(window),
            _ => {}
        }
    }

    /// `toggleInspector`: the column closes, or opens on the plugin it
    /// showed, else the first that docks there. Not in Zen.
    fn toggle_docked_inspector(&mut self, cx: &mut Context<Self>) {
        let chrome = self.chrome.read(cx);
        if chrome.workspace.zen {
            return;
        }
        let docked =
            |accessory: &&tether_ui::AccessoryButton| !accessory.status_meter && !accessory.hidden;
        let accessories = &chrome.accessories;
        let index = accessories.iter().position(|accessory| accessory.showing).or_else(|| {
            accessories.iter().enumerate().find(|(_, a)| docked(a)).map(|(index, _)| index)
        });
        if let Some(index) = index {
            self.toggle_inspector(index, None, cx);
        }
    }

    /// Keep Window on Top, as Settings ▸ General keeps it.
    fn toggle_on_top(&self, window: &mut Window) {
        let mut prefs = tether_desktop::quick::Preferences::load();
        prefs.always_on_top = !prefs.always_on_top;
        match prefs.try_save() {
            Ok(()) => platform::apply_preferences(),
            Err(error) => self.notice("Could Not Save Settings", &error.to_string(), window),
        }
    }

    fn open_palette(&mut self, switch: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.chrome.update(cx, |view, cx| {
            view.host_open = false;
            cx.notify();
        });
        let entries = if switch { self.switch_entries() } else { self.command_entries(cx) };
        let placeholder = if switch { "Find a terminal or host…" } else { "Find a command…" };
        let palette = cx.new(|cx| Palette::new(entries, placeholder, window, cx));
        let events = cx.subscribe_in(&palette, window, |this, _, event, window, cx| {
            this.palette_event(event, window, cx);
        });
        self.palette = Some((palette, events));
        cx.notify();
    }

    /// Quick Switch: the terminals in the strip, then every host.
    fn switch_entries(&self) -> Vec<palette::Entry> {
        let terminals = self.workspaces.strip().into_iter().filter_map(|id| {
            let host = self.host_of.get(&id)?;
            let host = self.hosts.iter().find(|candidate| candidate.id == *host)?;
            let title = self
                .titles
                .get(&id)
                .or_else(|| self.pinned.get(&id))
                .or_else(|| self.serials.get(&id))?;
            Some(palette::Entry {
                title: title.clone(),
                detail: host.display_name(),
                pick: Pick::Terminal(id),
            })
        });
        let hosts = self.hosts.iter().map(|host| palette::Entry {
            title: host.display_name(),
            detail: host.address(),
            pick: Pick::Host(host.id.clone()),
        });
        terminals.chain(hosts).collect()
    }

    /// The palette: the window's commands, then those the shown terminal's plugins offer.
    fn command_entries(&self, cx: &gpui::App) -> Vec<palette::Entry> {
        let state = self.menu_state(cx);
        let builtins = crate::commands::items()
            .filter(|(_, command)| *command != Command::Palette)
            .map(|(_, command)| palette::Entry {
                title: crate::menu_bar::title(command, &state),
                detail: self.bindings.label(command),
                pick: Pick::Command(command),
            });
        let plugins = self.shown().into_iter().flat_map(|pane| {
            self.command_offers(pane).into_iter().map(move |offer| palette::Entry {
                title: offer.title,
                detail: String::new(),
                pick: Pick::Plugin { pane, plugin: offer.plugin, command: offer.id },
            })
        });
        builtins.chain(plugins).collect()
    }

    fn palette_event(
        &mut self,
        event: &palette::Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_palette(window, cx);
        match event {
            palette::Event::Choose(Pick::Command(command)) => self.perform(*command, window, cx),
            palette::Event::Choose(Pick::Terminal(id)) => {
                self.focus_terminal(*id);
                self.sync(cx);
            }
            palette::Event::Choose(Pick::Host(id)) => self.choose_host(id, window, cx),
            palette::Event::Choose(Pick::Plugin { pane, plugin, command }) => {
                self.run_plugin_command(*pane, plugin, command);
                self.sync(cx);
            }
            palette::Event::Close => {}
        }
    }

    pub(crate) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Text an input method committed.
    pub(crate) fn type_text(&self, text: &str) {
        self.send(crate::ime::typed(text));
    }

    /// `cycleTab`, among the current host's tabs.
    fn cycle_tab(&mut self, forward: bool) {
        let visible: Vec<WorkspaceId> = self
            .workspaces
            .pages()
            .iter()
            .filter(|page| {
                page.terminals.iter().any(|id| self.host_of.get(id) == Some(&self.current))
            })
            .map(|page| page.id)
            .collect();
        self.workspaces = self.workspaces.cycling_tab_among(&visible, forward);
    }

    fn send(&self, input: TerminalInput) {
        let Some(id) = self.shown() else { return };
        if !self.is_live(id) {
            return;
        }
        let Some(session) = self.panes.get(&id).map(|pane| pane.session.clone()) else { return };
        let waits = self.plugins.input_waits(id);
        self.plugins.dispatch_key(id, input, waits, move |input| {
            if let Err(error) = session.send(input) {
                eprintln!("tether-desktop: input: {error}");
            }
        });
    }
}

/// The key as the terminal encodes it.
fn stroke(keystroke: &Keystroke) -> Stroke<'_> {
    let modifiers = keystroke.modifiers;
    Stroke {
        key: &keystroke.key,
        key_char: keystroke.key_char.as_deref(),
        shift: modifiers.shift,
        alt: modifiers.alt,
        control: modifiers.control,
        platform: modifiers.platform,
    }
}
