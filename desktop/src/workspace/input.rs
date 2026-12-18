//! Keys, commands and the palette: what the person asks of the window.

use cordis_core::terminal::Input;
use cordis_desktop_core::hosts::ConnectionMethod;
use cordis_desktop_core::settings::Route;
use cordis_desktop_core::workspaces::WorkspaceId;
use gpui::{Context, KeyDownEvent, Keystroke, Window, prelude::*};

use super::Desktop;
use super::window::keep_open;
use crate::commands::Command;
use crate::palette::{self, Palette, Pick};
use crate::platform;

impl Desktop {
    /// Heard before the terminal in front does (the capture phase): a
    /// plugin's chord, then the window's bindings. What neither takes is
    /// the terminal's view's, which sends it to the shell.
    pub(crate) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The layout can use the same modifiers as a workspace or plugin shortcut.
        if cordis_view::prefers_native_text(event) {
            return;
        }
        #[cfg(windows)]
        if self.change_chrome_focus(&event.keystroke, window, cx) {
            cx.stop_propagation();
            return;
        }
        let keystroke = &event.keystroke;
        // The host picker can invoke its displayed shortcuts while its search has focus.
        if !self.has_keyboard(window, cx) {
            #[cfg(windows)]
            if self.bindings.lookup(keystroke) == Some(Command::WindowMenu) {
                if !event.is_held {
                    platform::show_window_menu(window);
                }
                cx.stop_propagation();
                return;
            }
            if self.chrome.read(cx).host_picker_has_focus(window, cx)
                && self.picker_shortcut(keystroke, window, cx)
            {
                cx.stop_propagation();
            }
            return;
        }
        if keystroke.key == "escape" && self.escape(cx) {
            cx.stop_propagation();
            return;
        }
        if self.plugin_key(keystroke, cx) {
            cx.stop_propagation();
            self.sync(cx);
            return;
        }
        #[cfg(windows)]
        if keystroke.key == "menu" && !keystroke.modifiers.modified() {
            self.perform(Command::TerminalContextMenu, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.paste_on_control_v(keystroke, window, cx) {
            cx.stop_propagation();
            return;
        }
        if let Some(command) = self.bindings.lookup(keystroke) {
            #[cfg(windows)]
            if event.is_held && command == Command::WindowMenu {
                cx.stop_propagation();
                return;
            }
            self.perform(command, window, cx);
            cx.stop_propagation();
        }
    }

    #[cfg(windows)]
    fn change_chrome_focus(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let chrome = self.chrome.read(cx);
        let status = chrome.status_has_focus(window);
        let tabs = chrome.tabs_have_focus(window);
        if !status && !tabs {
            return false;
        }
        let command = self.bindings.lookup(keystroke);
        let escape = keystroke.key == "escape" && !keystroke.modifiers.modified();
        let leave = escape
            || (tabs && keystroke.key == "tab" && !keystroke.modifiers.modified())
            || (status && command == Some(Command::FocusStatus))
            || (tabs && command == Some(Command::FocusTabs));
        if leave {
            if escape {
                self.dismiss_plugin_popup(cx);
            }
            window.focus(&self.focus, cx);
            cx.notify();
        } else if let Some(command @ (Command::FocusTabs | Command::FocusStatus)) = command {
            self.perform(command, window, cx);
        } else {
            return false;
        }
        true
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

    /// A key typed in the host picker's search: a host's shortcut, shown
    /// on its row, picks that host. `false` for any other key.
    pub(crate) fn picker_shortcut(
        &mut self,
        keystroke: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(command @ Command::Host(_)) = self.bindings.lookup(keystroke) else {
            return false;
        };
        if self.plugin_chord(self.shown(), &crate::commands::key_binding(keystroke)).is_some() {
            return false;
        }
        self.perform(command, window, cx);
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
            #[cfg(windows)]
            AppMenu => self.open_application_menu(window, cx),
            #[cfg(windows)]
            FocusStatus => self.chrome.update(cx, |view, cx| view.focus_status(window, cx)),
            #[cfg(windows)]
            FocusTabs => self.chrome.update(cx, |view, cx| view.focus_tabs(window, cx)),
            #[cfg(windows)]
            TerminalContextMenu => self.open_keyboard_terminal_menu(window, cx),
            #[cfg(windows)]
            WindowMenu => platform::show_window_menu(window),
            NewTab | ReopenTab | NewTerminal | CloseTerminal | CloseTab | Split(_) | JoinSplits
            | Rename | RenameTab | Reconnect => self.perform_terminal(command, window, cx),
            PreviousTerminal | NextTerminal | PreviousTab | NextTab | Tab(_) => {
                self.perform_cycle(command)
            }
            Paste => self.paste(window, cx),
            Copy => self.copy(cx),
            Find => self.begin_find(window, cx),
            FindNext => self.find_step(true, window, cx),
            FindPrevious => self.find_step(false, window, cx),
            PreviousPrompt => self.jump_to_prompt(true, cx),
            NextPrompt => self.jump_to_prompt(false, cx),
            CopyLastOutput => self.copy_last_output(cx),
            TextBigger => self.step_text_size(Some(1), cx),
            TextSmaller => self.step_text_size(Some(-1), cx),
            TextActualSize => self.step_text_size(None, cx),
            Broadcast => self.toggle_broadcast(),
            QuickSelect => self.quick_select(cx),
            KeepInBackground => self.keep_in_background(cx),
            Settings | ManageHosts | ChangeHost | ConnectSsh | ConnectTunnel | Host(_)
            | Palette | QuickSwitch | QuickTerminal | OpenPath => {
                self.perform_chrome(command, window, cx)
            }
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
            Tab(index) => {
                if let Some(page) = self.host_pages().get(index) {
                    self.workspaces = self.workspaces.selecting_page(*page);
                }
            }
            _ => {}
        }
    }

    /// ⌘C: the selection in the terminal in front.
    fn copy(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown().and_then(|id| self.terminals.live(id));
        if let Some(text) = shown.and_then(|pane| pane.view.read(cx).copy()) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
    }

    fn jump_to_prompt(&mut self, older: bool, cx: &mut Context<Self>) {
        if let Some(pane) = self.shown().and_then(|id| self.terminals.live(id)) {
            pane.view.update(cx, |view, cx| view.jump_to_prompt(older, cx));
        }
    }

    fn copy_last_output(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown().and_then(|id| self.terminals.live(id));
        if let Some(text) = shown.and_then(|pane| pane.view.read(cx).last_output()) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
    }

    /// Quick Select's labels on the terminal in front, or off it.
    fn quick_select(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown().and_then(|id| self.terminals.live(id));
        if let Some(view) = shown.map(|pane| pane.view.clone()) {
            view.update(cx, |view, cx| view.quick_select(cx));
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
                        view.picker = cordis_ui_gpui::Picker::default();
                        cx.notify();
                    });
                    window.focus(&self.focus, cx);
                    self.choose_host(&host, window, cx);
                }
            }
            Palette | QuickSwitch | ConnectSsh | ConnectTunnel => {
                self.open_palette(command, window, cx)
            }
            QuickTerminal => platform::toggle_quick_terminal(),
            OpenPath => self.ask_open_path(window, cx),
            _ => {}
        }
    }

    /// The window itself: Zen, the tab bar, closing, quitting, its size.
    fn perform_window(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        use Command::*;
        match command {
            Zen | ToggleTabs => {
                #[cfg(windows)]
                if self.chrome.read(cx).tabs_have_focus(window)
                    || (command == Zen && self.chrome.read(cx).status_has_focus(window))
                {
                    window.focus(&self.focus, cx);
                }
                self.chrome.update(cx, |view, cx| {
                    if command == Zen {
                        view.workspace.zen = !view.workspace.zen;
                    } else {
                        view.workspace.tab_bar = !view.workspace.tab_bar;
                    }
                    view.host_open = false;
                    cx.notify();
                });
            }
            CloseWindow => {
                let desktop = cx.entity().downgrade();
                if keep_open(desktop, window, cx) {
                    window.remove_window();
                }
            }
            Quit => self.request_quit(window, cx),
            Minimize => window.minimize_window(),
            FullScreen => {
                #[cfg(windows)]
                if platform::toggle_workspace_fullscreen() {
                    return;
                }
                window.toggle_fullscreen();
            }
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
        let docked = |accessory: &&cordis_ui_gpui::AccessoryButton| {
            !accessory.status_meter && !accessory.hidden
        };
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
        let mut prefs = cordis_desktop_core::quick::Preferences::load();
        prefs.always_on_top = !prefs.always_on_top;
        match prefs.try_save() {
            Ok(()) => platform::apply_preferences(),
            Err(error) => self.notice("Could Not Save Settings", &error.to_string(), window),
        }
    }

    fn open_palette(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        self.chrome.update(cx, |view, cx| {
            view.host_open = false;
            cx.notify();
        });
        let (entries, placeholder) = match command {
            Command::ConnectSsh => (self.connection_entries(false), "Choose an SSH route…"),
            Command::ConnectTunnel => (self.connection_entries(true), "Choose a tunnel…"),
            Command::QuickSwitch => (self.switch_entries(), "Find a terminal or host…"),
            _ => (self.command_entries(cx), "Find a command…"),
        };
        let palette = cx.new(|cx| Palette::new(entries, placeholder, window, cx));
        let events = cx.subscribe_in(&palette, window, |this, _, event, window, cx| {
            this.palette_event(event, window, cx);
        });
        self.palette = Some((palette, events));
        cx.notify();
    }

    /// Each row names the route it will save and open. A jump chain and the
    /// direct address are distinct choices, even for the same host.
    fn connection_entries(&self, tunnels: bool) -> Vec<palette::Entry> {
        let mut entries = Vec::new();
        for host in self.hosts.iter().filter(|h| !h.is_this_machine() && h.problem.is_none()) {
            let mut add = |method: ConnectionMethod, endpoint: String| {
                entries.push(palette::Entry {
                    title: host.display_name(),
                    detail: format!("{} · {endpoint}", method.label()),
                    pick: Pick::Connect(host.id.clone(), method),
                });
            };
            if tunnels {
                if let Some(name) = &host.tunnel {
                    add(ConnectionMethod::Tunnel, name.clone());
                }
            } else if !host.hostname.is_empty() {
                add(ConnectionMethod::Direct, host.address());
                if !host.jumps.is_empty()
                    && let Ok(chain) = host.chain(&self.hosts)
                {
                    let path =
                        chain.iter().map(|hop| hop.display_name()).collect::<Vec<_>>().join(" → ");
                    add(ConnectionMethod::JumpHosts, format!("{path} → {}", host.address()));
                }
            }
        }
        if tunnels {
            entries.push(palette::Entry {
                title: "Add Tunnel Host…".into(),
                detail: "Published SSH hostname".into(),
                pick: Pick::AddTunnel,
            });
        }
        entries
    }

    fn connect_profile(
        &mut self,
        id: &str,
        method: ConnectionMethod,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.hosts.iter().find(|host| host.id == id) else { return };
        let selected = cordis_desktop_core::hosts::Host { method: Some(method), ..host.clone() };
        if let Some(problem) = selected.route_problem() {
            self.notice("Could Not Connect", &problem, window);
            return;
        }
        let Some(library) = self.library.as_mut() else { return };
        let has_saved_method = library
            .record(id)
            .is_some_and(|record| record["profile"]["connectionMethod"].is_string());
        if host.method != Some(method) || !has_saved_method {
            let Some(mut edit) = library.edit_of(id) else { return };
            edit.method = Some(method);
            if let Err(problem) = library.save(&edit, &platform::DeviceKeychain) {
                self.notice("Could Not Save Connection Method", &problem, window);
                return;
            }
            self.refresh_hosts(cx);
        }
        // A library refresh may have applied a concurrent profile change.
        if !self.hosts.contains(&selected) {
            self.notice(
                "Could Not Connect",
                "The host configuration changed. Select the route again.",
                window,
            );
            return;
        }
        self.move_to_host(id.to_owned());
        self.open(None, window, cx);
        self.sync(cx);
    }

    /// Quick Switch: the terminals in the strip, then every host.
    fn switch_entries(&self) -> Vec<palette::Entry> {
        let terminals = self.workspaces.strip().into_iter().filter_map(|id| {
            let host = self.terminals.host(id)?;
            let host = self.hosts.iter().find(|candidate| candidate.id == host)?;
            let names = &self.terminals.get(id)?.names;
            let title = names.title.as_ref().or(names.pinned.as_ref()).unwrap_or(&names.serial);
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
            palette::Event::Choose(Pick::AddTunnel) => self.open_settings(
                Some(Route::showing(Some(cordis_desktop_core::settings::Page::NewTunnelHost))),
                cx,
            ),
            palette::Event::Choose(Pick::Connect(id, method)) => {
                self.connect_profile(id, *method, window, cx)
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

    /// `cycleTab`, among the current host's tabs.
    fn cycle_tab(&mut self, forward: bool) {
        self.workspaces = self.workspaces.cycling_tab_among(&self.host_pages(), forward);
    }

    /// The tabs the current host shows, in the tab bar's order.
    fn host_pages(&self) -> Vec<WorkspaceId> {
        self.workspaces
            .pages()
            .iter()
            .filter(|page| {
                page.terminals
                    .iter()
                    .any(|id| self.terminals.host(*id) == Some(self.current.as_str()))
            })
            .map(|page| page.id)
            .collect()
    }

    /// Typed input for the terminal on screen.
    pub(super) fn send(&self, input: Input) {
        if let Some(id) = self.shown() {
            self.send_to(id, input);
        }
    }
}
