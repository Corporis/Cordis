//! The window and the workspace in it, as the Mac `TabSet` keeps it: one
//! chip per terminal, tabs that lay terminals out, and the chrome.
//!
//! The chrome reports clicks as [`ChromeEvent`]s; this view applies them to
//! [`Workspaces`] and hands the chrome the chips. Each terminal is a
//! `TerminalView` laid out in its share of the terminal rect (`canvas.rs`);
//! what it tells the workspace is `terminals.rs`.

use std::sync::Arc;

use cordis_desktop_core::labels::{self, Label};
use cordis_desktop_core::quick::{Preferences, TerminalAppearance};
use cordis_desktop_core::settings::{Page as SettingsPage, Route};
use cordis_desktop_core::split::{PaneId, Path};
use cordis_desktop_core::workspaces::{WorkspaceId, Workspaces};
use cordis_ui_gpui::{ChromeEvent, ChromeView, Ink};
use gpui::{App, Context, Entity, FocusHandle, Subscription, Window};
use tokio::runtime::Runtime;

use crate::palette::Palette;

mod attention;
mod background;
mod cache_sweep;
mod chrome_input;
mod clipboard;
mod find;
mod frames;
mod input;
#[cfg(target_os = "ios")]
mod noticed;
mod panes;
mod phone;
mod session_history;
mod table;
mod terminals;
mod window;

pub(crate) use table::Terminals;
pub use window::run;

/// A divider being dragged: whose tab, which branch.
pub(crate) struct Drag {
    pub page: WorkspaceId,
    pub path: Path,
    #[cfg(windows)]
    pub grip: f32,
    #[cfg(windows)]
    pub moved: bool,
}

/// What a chip's rename field names: its terminal, or the tab it is the
/// focused terminal of (Rename Tab).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Renaming {
    Terminal(PaneId),
    Tab(WorkspaceId),
}

pub(crate) struct Desktop {
    pub(crate) chrome: Entity<ChromeView>,
    pub(crate) workspaces: Workspaces,
    /// Every terminal and all that is kept about it: made with its id,
    /// dropped in `forget`.
    pub(crate) terminals: Terminals,
    /// The library, this machine first.
    pub(crate) hosts: Vec<cordis_desktop_core::hosts::Host>,
    /// The host library, written here; `None` when it could not be opened.
    pub(crate) library: Option<cordis_desktop_core::library::Library>,
    /// The Settings window, once opened.
    pub(crate) settings: Option<crate::settings_window::Settings>,
    /// The host the window shows; the strip is its terminals.
    pub(crate) current: String,
    /// The host ids behind the picker's rows, in order.
    picker_ids: Vec<String>,
    /// Hosts whose keep-password question was answered Not Now this run.
    pub(crate) kept_declined: std::collections::HashSet<String>,
    /// Saved passwords a host refused this run, not offered again.
    pub(crate) refused: crate::connect::Refused,
    /// Hosts whose lost-connection question is up: one at a time each.
    pub(crate) lost_asking: std::collections::HashSet<String>,
    /// Hosts whose connection went while the app was away: their terminals
    /// reconnect when it is back in front, without asking.
    pub(crate) lost_away: std::collections::HashSet<String>,
    /// What a phone keeps running while the app is away, and when it was.
    pub(crate) background: cordis_desktop_core::background::Background,
    /// Logins kept a while after their last terminal closed, by host.
    pub(crate) kept: std::collections::HashMap<String, crate::hosting::kept::Kept>,
    /// The keyboard is guarded: the terminal in front waits at a password
    /// prompt (`platform::guard_keyboard`).
    pub(crate) guarding: bool,
    /// Tabs whose typing goes to every terminal in them (Broadcast Input).
    pub(crate) broadcasting:
        std::collections::HashSet<cordis_desktop_core::workspaces::WorkspaceId>,
    /// Where a login's questions go.
    pub(crate) questions: tokio::sync::mpsc::UnboundedSender<crate::connect::Question>,
    /// A close is being checked or asked; another waits for it.
    pub(crate) closing: bool,
    /// A frame was asked for after input and is being waited on (`frames`).
    frame_expected: bool,
    /// The chip that is a rename field: the name is its, wherever the chip is by then.
    renaming: Option<Renaming>,
    /// The terminal the host bar's find field searches, while it is up.
    finding: Option<cordis_desktop_core::split::PaneId>,
    /// A terminal's menu open on a phone's screen, waiting on a pick.
    pub(crate) phone_menu: Option<crate::menus::PhoneMenu>,
    /// Whether the window is the active one: a phone's app in front.
    pub(crate) foreground: bool,
    /// This Mac's terminals, served to the person's other devices.
    pub(crate) devices: Option<crate::handoff::Serving>,
    pub(crate) devices_generation: u64,
    /// Macs continued from through Handoff, listed for this run while a
    /// terminal is on them; never in the library.
    pub(crate) continued: Vec<crate::handoff::Continued>,
    pub(crate) drag: Option<Drag>,
    pub(crate) focus: FocusHandle,
    pub(crate) palette: Option<(Entity<Palette>, Subscription)>,
    /// The host picker's own window, while it is open over the terminals.
    #[cfg(any(target_os = "macos", windows))]
    pub(crate) picker_window: Option<crate::picker_window::Shown>,
    /// Settings, from the request until its window exists.
    pub(crate) settings_opening:
        Option<crate::settings_window::corporis_window::Opening<cordis_ui_gpui::SettingsView>>,
    #[cfg(windows)]
    pub(crate) tooltip_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    pub(crate) bindings: crate::commands::Bindings,
    /// The quick terminal's chords, by slot, that the system would not
    /// register: Settings ▸ General says so.
    pub(crate) quick_unregistered: [bool; 2],
    appearance: TerminalAppearance,
    #[cfg(windows)]
    opacity_preview: Option<u8>,
    /// Whether the window draws dark: the system's choice, unless Settings forces one.
    window_dark: bool,
    pub(crate) runtime: Arc<Runtime>,
    /// Every plugin, the built-in ones included, and what each has on which terminal.
    pub(crate) plugins: crate::plugin_host::Plugins,
    pub(crate) history: session_history::History,
    pub(crate) apple: crate::apple::Apple,
    /// The menu bar as installed, replaced when the window's state changes it.
    pub(crate) menu_bar: Option<crate::menu_bar::MenuBar>,
    /// `--open NAME`, until the host is listed or the wait for it is over.
    open_at_launch: Option<(String, std::time::Instant)>,
    /// Another device's notice, tapped: its terminal, until a tab lands on
    /// it or the wait for one is over (`noticed.rs`).
    #[cfg(target_os = "ios")]
    noticed: Option<(cordis_plugin::TerminalTarget, std::time::Instant)>,
    _chrome_events: Subscription,
}

impl Desktop {
    fn new(
        chrome: Entity<ChromeView>,
        runtime: Arc<Runtime>,
        open: Option<String>,
        #[cfg(windows)] activated_by_ssh_link: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (events, focus, questions) = Self::wire(&chrome, window, cx);
        let (library, unopened) = Self::open_library();
        let plugins = Self::load_plugins(&runtime, window, cx);
        let preferences = Preferences::load();
        let bindings = preferences.key_bindings.unwrap_or_default();
        let mut desktop = Self {
            chrome,
            workspaces: Workspaces::default(),
            terminals: Terminals::default(),
            current: cordis_desktop_core::hosts::LOCAL_ID.to_owned(),
            hosts: Vec::new(),
            library,
            settings: None,
            picker_ids: Vec::new(),
            kept_declined: std::collections::HashSet::new(),
            refused: Default::default(),
            lost_asking: std::collections::HashSet::new(),
            lost_away: std::collections::HashSet::new(),
            background: Default::default(),
            kept: std::collections::HashMap::new(),
            guarding: false,
            broadcasting: std::collections::HashSet::new(),
            questions,
            closing: false,
            frame_expected: false,
            renaming: None,
            finding: None,
            phone_menu: None,
            foreground: window.is_window_active(),
            devices: None,
            devices_generation: 0,
            continued: Vec::new(),
            drag: None,
            focus,
            palette: None,
            #[cfg(any(target_os = "macos", windows))]
            picker_window: None,
            settings_opening: None,
            #[cfg(windows)]
            tooltip_bounds: None,
            bindings: crate::commands::Bindings::for_app(bindings, cx),
            quick_unregistered: [false; 2],
            appearance: preferences.terminal,
            #[cfg(windows)]
            opacity_preview: None,
            window_dark: cordis_ui_gpui::is_dark(crate::pane::system_window_appearance(
                window.appearance(),
            )),
            runtime,
            plugins,
            history: session_history::History::open(preferences.history_lines),
            apple: crate::apple::Apple::at_launch(),
            menu_bar: None,
            open_at_launch: open.map(|name| (name, std::time::Instant::now())),
            #[cfg(target_os = "ios")]
            noticed: None,
            _chrome_events: events,
        };
        desktop.finish_launch(
            preferences.terminal,
            preferences.open_local,
            unopened,
            #[cfg(windows)]
            activated_by_ssh_link,
            window,
            cx,
        );
        desktop
    }

    /// The chrome's clicks, the keyboard focus and the login questions' channel.
    fn wire(
        chrome: &Entity<ChromeView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Subscription, FocusHandle, tokio::sync::mpsc::UnboundedSender<crate::connect::Question>)
    {
        let events = cx.subscribe_in(chrome, window, |this, _, event, window, cx| {
            this.chrome_event(event.clone(), window, cx);
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let questions = Self::listen(window, cx);
        (events, focus, questions)
    }

    fn open_library() -> (Option<cordis_desktop_core::library::Library>, Option<String>) {
        match crate::host_library::open() {
            Ok(library) => (Some(library), None),
            Err(problem) => (None, Some(problem)),
        }
    }

    fn load_plugins(
        runtime: &Runtime,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> crate::plugin_host::Plugins {
        let mut registry = crate::builtins::registry();
        cordis_desktop_core::web_plugins::register_installed(&mut registry);
        crate::plugin_host::Plugins::new(registry, runtime.handle().clone(), window, cx)
    }

    /// The hosts listed, the first terminal or the first sync, and what launch has to say.
    fn finish_launch(
        &mut self,
        terminal: TerminalAppearance,
        open_local: bool,
        unopened: Option<String>,
        #[cfg(windows)] activated_by_ssh_link: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hosts = self.listed();
        #[cfg(target_os = "macos")]
        self.follow_typed_ssh(cx);
        self.set_terminal_appearance(terminal, cx);
        self.restore_column_widths(cx);
        let prefs = cordis_desktop_core::quick::Preferences::load();
        let order = cordis_ui::phone::bar_order(&prefs.key_bar);
        self.chrome.update(cx, |view, _| view.phone.key_order = order);
        #[cfg(windows)]
        let open_local = open_local && !activated_by_ssh_link;
        let reopen = prefs.reopen_tabs && self.open_at_launch.is_none();
        // A host named at launch, the tabs left open, or else this machine.
        let opened = self.open_named_host(window, cx)
            || (reopen && self.reopen_left_open(window, cx))
            || (self.open_at_launch.is_none() && open_local && self.open_here(window, cx));
        if !opened {
            self.sync(cx);
        }
        if let Some(problem) = unopened {
            let dialog =
                cordis_desktop_core::dialog::Dialog::notice(crate::host_library::UNOPENED, problem);
            self.tell(dialog, cx);
        }
        self.reach_home(window, cx);
        self.follow_handoff(cx);
        self.sweep_cache_on_a_timer(window, cx);
        self.expire_kept_on_a_timer(window, cx);
        self.watch_links_on_a_timer(window, cx);
        #[cfg(target_os = "ios")]
        crate::platform::install_pinch(window);
        cx.observe_window_activation(window, |this, window, cx| {
            crate::stall_watch::set_active(window.is_window_active());
            let _doing = cordis_desktop_core::stall::doing("window activation");
            this.foreground = window.is_window_active();
            #[cfg(windows)]
            if !this.foreground {
                this.cancel_plugin_popup_resize(cx);
            }
            this.note_foreground();
            this.mark_seen();
            this.reconnect_lost_away(window, cx);
            this.sync(cx);
            this.sync_tab_chips(cx);
        })
        .detach();
    }

    fn chrome_event(&mut self, event: ChromeEvent, window: &mut Window, cx: &mut Context<Self>) {
        let _doing = cordis_desktop_core::stall::doing("chrome event");
        #[cfg(windows)]
        if event == ChromeEvent::AppMenu {
            self.open_application_menu(window, cx);
            return;
        }
        #[cfg(windows)]
        if let ChromeEvent::StatusOverflow { indices, anchor } = event {
            self.open_status_menu(&indices, anchor, window, cx);
            return;
        }
        #[cfg(windows)]
        if let ChromeEvent::StatusAnchorMoved { index, anchor } = event {
            self.move_status_popup_anchor(index, anchor, cx);
            return;
        }
        #[cfg(windows)]
        if let ChromeEvent::TabsMenu { anchor, placement } = event {
            self.open_tabs_menu(anchor, placement, window, cx);
            return;
        }
        if self.phone_event(&event, window, cx) {
            self.follow_screen(window, cx);
            self.sync(cx);
            return;
        }
        // Choosing a terminal that is already open shows it; opening one does too (`open`).
        let opens = matches!(
            event,
            ChromeEvent::Select(_) | ChromeEvent::ActivateTab(_) | ChromeEvent::PickHost(_)
        );
        self.window_chrome_event(event, window, cx);
        if opens {
            self.show_terminal(window, cx);
        }
        self.follow_screen(window, cx);
    }

    fn window_chrome_event(
        &mut self,
        event: ChromeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let strip = self.strip();
        match event {
            // A second click on the selected chip opens its menu (`handleTabClick`).
            ChromeEvent::Select(index) => match strip.get(index) {
                Some(id) if self.workspaces.selected() == Some(*id) => {
                    self.open_tab_menu(*id, window, cx)
                }
                Some(id) => self.workspaces = self.workspaces.selecting(*id),
                None => {}
            },
            ChromeEvent::ActivateTab(index) => {
                if let Some(id) = strip.get(index) {
                    self.workspaces = self.workspaces.selecting(*id);
                }
            }
            ChromeEvent::TabMenuAt { index, x, y } => {
                if let Some(&id) = strip.get(index) {
                    self.open_tab_menu_at(id, gpui::point(gpui::px(x), gpui::px(y)), window, cx);
                }
                // A dismissed keyboard menu gives focus back to its tab.
                return;
            }
            ChromeEvent::Menu(index) => {
                if let Some(id) = strip.get(index) {
                    self.open_tab_menu(*id, window, cx);
                }
            }
            ChromeEvent::Close(index) => {
                if let Some(id) = strip.get(index) {
                    self.request_close(*id, window, cx);
                }
            }
            ChromeEvent::NewTab => self.open(None, window, cx),
            ChromeEvent::Renamed(_, name) => self.finish_rename(&name),
            ChromeEvent::RenameCancelled => self.renaming = None,
            // The field keeps the keyboard while the query or selected match changes.
            ChromeEvent::Find(text) => return self.find_text(&text, cx),
            ChromeEvent::FindStep { older } => return self.find_step(older, window, cx),
            ChromeEvent::FindEnded => self.end_find(window, cx),
            ChromeEvent::PickHost(index) => {
                if let Some(id) = self.picker_ids.get(index).cloned() {
                    self.choose_host(&id, window, cx);
                }
            }
            ChromeEvent::Reconnect => self.reconnect(window, cx),
            ChromeEvent::Settings => self.open_settings(None, cx),
            // Hosts are managed in Settings ▸ Identities (`SettingsRoute.show`).
            ChromeEvent::AddHost => {
                self.open_settings(Some(Route::showing(Some(SettingsPage::NewHost))), cx)
            }
            ChromeEvent::ManageHosts => self.open_settings(Some(Route::showing(None)), cx),
            ChromeEvent::Accessory(index) => self.toggle_inspector(index, None, cx),
            ChromeEvent::StatusAccessory(index, anchor) => {
                self.toggle_inspector(index, Some(anchor), cx)
            }
            #[cfg(windows)]
            ChromeEvent::HostPickerClosed if self.chrome.read(cx).status_has_focus(window) => {
                self.sync(cx);
                return;
            }
            other => self.chrome_gesture(other, window, cx),
        }
        window.focus(&self.focus, cx);
        self.sync(cx);
    }

    /// `rename`: an empty terminal name clears the pin; an empty tab name
    /// keeps the old one.
    fn finish_rename(&mut self, name: &str) {
        match self.renaming.take() {
            Some(Renaming::Terminal(id)) => self.pin_name(id, name),
            Some(Renaming::Tab(page)) => {
                self.workspaces = self.workspaces.renaming_page(page, name)
            }
            None => {}
        }
    }

    /// A terminal's own name, as Rename Terminal gives it; empty clears it.
    pub(crate) fn pin_name(&mut self, id: PaneId, name: &str) {
        let Some(terminal) = self.terminals.get_mut(id) else { return };
        let name = name.trim();
        terminal.names.pinned = (!name.is_empty()).then(|| name.to_owned());
    }

    /// The one place the chips are worked out (`TerminalLabels`) and handed
    /// to the chrome, which is a separate view and draws from its own copy.
    pub(crate) fn sync(&mut self, cx: &mut Context<Self>) {
        let _doing = cordis_desktop_core::stall::doing("sync");
        // Every refresh of the list ends here, whoever read it.
        self.release_continued();
        self.leave_missing_hosts();
        self.follow_find(cx);
        self.mark_seen();
        self.guard_keyboard();
        #[cfg(not(windows))]
        self.persist_history();
        self.name_terminals(cx);
        self.keep_working(cx);
        let (mark, presence) = self.status();
        let route = self.route_shown();
        let (rows, ids) = self.host_rows();
        self.picker_ids = ids;
        let host = self.listed_current().map(|host| host.display_name()).unwrap_or_default();
        let (commands, new_terminal) = self.phone_commands(mark);
        let groups = self.terminal_groups();
        let syncing = self.syncing();
        self.chrome.update(cx, |view, cx| {
            if view.phone.commands != commands
                || view.phone.new_terminal != new_terminal
                || view.phone.groups != groups
                || view.phone.syncing != syncing
            {
                view.phone.commands = commands;
                view.phone.new_terminal = new_terminal;
                view.phone.groups = groups;
                view.phone.syncing = syncing;
                cx.notify();
            }
            if view.mark != mark
                || view.presence != presence
                || view.hosts != rows
                || view.host != host
                || view.route != route
            {
                view.mark = mark;
                view.presence = presence;
                view.hosts = rows;
                view.host = host;
                view.route = route;
                cx.notify();
            }
        });
        self.sync_plugins(cx);
        self.advertise_terminal();
        self.refresh_menu_bar(cx);
        cx.notify();
    }

    /// The chip a rename field is on: its terminal's, or its tab's focused one.
    fn renaming_chip(&self, renaming: Renaming) -> Option<PaneId> {
        match renaming {
            Renaming::Terminal(id) => Some(id),
            Renaming::Tab(page) => {
                self.workspaces.pages().iter().find(|p| p.id == page).map(|p| p.focused)
            }
        }
    }

    pub(crate) fn sync_tab_chips(&self, cx: &mut Context<Self>) {
        let selected = self.shown();
        let strip = self.strip();
        // A rename's field stays on its chip, or ends with it.
        let renaming = self.renaming.map(|renaming| {
            let chip = self.renaming_chip(renaming)?;
            strip.iter().position(|other| *other == chip)
        });
        let chips: Vec<cordis_ui::Tab> = strip
            .iter()
            .copied()
            .map(|id| {
                let mark = self.plugins.mark(id);
                let indicator = self.plugin_indicator(id).map(|mark| (mark.color, mark.label));
                let attention = self.terminals.get(id).map(|record| record.attention);
                cordis_ui::Tab {
                    title: mark
                        .as_ref()
                        .map(|mark| mark.title.clone())
                        .unwrap_or_else(|| self.title_of(id).unwrap_or_default()),
                    selected: selected == Some(id),
                    symbol: mark.map(|mark| mark.symbol).unwrap_or_default(),
                    indicator,
                    waiting: attention.is_some_and(|attention| attention.waiting),
                    progress: attention.and_then(|attention| {
                        attention::chip_meter(attention.sending, attention.progress)
                    }),
                }
            })
            .collect();
        self.chrome.update(cx, |view, cx| {
            if let Some(index) = renaming {
                view.move_rename(index, cx);
            }
            view.tab_scroll.set_order(strip.into_iter().map(|id| id.0).collect());
            if view.tabs != chips {
                view.tabs = chips;
                cx.notify();
            }
        });
    }

    /// Every host's chips, numbered among their own host's (`TerminalLabels`):
    /// the strip shows the current host's, a Handoff names them all.
    fn name_terminals(&mut self, _cx: &mut Context<Self>) {
        let home = label_home();
        let rows: Vec<(String, Label)> = self
            .workspaces
            .strip()
            .into_iter()
            .filter_map(|id| {
                Some((self.terminals.host(id)?.to_owned(), self.label(id, home.as_deref())))
            })
            .collect();
        let titles = labels::titles_by_host(&rows);
        for id in self.terminals.ids().collect::<Vec<_>>() {
            let title = titles.get(&id);
            if let Some(terminal) = self.terminals.get_mut(id) {
                terminal.names.title = title.cloned();
            }
            #[cfg(windows)]
            if let Some(pane) = self.terminals.live(id) {
                pane.view.update(_cx, |view, cx| view.set_accessible_name(title.cloned(), cx));
            }
        }
    }

    /// What a chip is named from (`TabSet.label(for:)`).
    fn label(&self, id: PaneId, home: Option<&str>) -> Label {
        let pane = self.terminals.live(id);
        let names = self.terminals.get(id).map(|terminal| &terminal.names);
        #[cfg(windows)]
        let home =
            home.filter(|_| self.terminals.host(id) == Some(cordis_desktop_core::hosts::LOCAL_ID));
        Label {
            id: Some(id),
            pinned: names.and_then(|names| names.pinned.clone()),
            command: pane.and_then(|pane| pane.command.clone()),
            directory: labels::directory_name(
                pane.and_then(|pane| pane.directory.as_deref()),
                home,
            ),
            serial: names.map(|names| names.serial.clone()).unwrap_or_default(),
            ..Label::default()
        }
    }

    /// ⌘R, Rename Terminal: the chip becomes a field holding its name
    /// without a twin number (`renameSeed`).
    pub(crate) fn begin_rename(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.strip().iter().position(|other| *other == id) else {
            return;
        };
        let home = label_home();
        let seed = labels::seed(&self.label(id, home.as_deref()));
        self.renaming = Some(Renaming::Terminal(id));
        self.reveal_tab_bar(cx);
        self.chrome.update(cx, |view, cx| view.begin_rename(index, &seed, window, cx));
    }

    /// Rename Tab: the tab's name, edited on its focused chip (`beginRenamingTab`).
    pub(crate) fn begin_rename_tab(
        &mut self,
        page: WorkspaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.workspaces.pages().iter().find(|p| p.id == page) else { return };
        let Some(index) = self.strip().iter().position(|other| *other == tab.focused) else {
            return;
        };
        let seed = tab.name.clone();
        self.renaming = Some(Renaming::Tab(page));
        self.reveal_tab_bar(cx);
        self.chrome.update(cx, |view, cx| view.begin_rename(index, &seed, window, cx));
    }

    /// A field on a chip needs the strip on screen (`revealTabBar`).
    fn reveal_tab_bar(&self, cx: &mut Context<Self>) {
        self.chrome.update(cx, |view, cx| {
            view.workspace.zen = false;
            view.workspace.tab_bar = true;
            cx.notify();
        });
    }

    /// The chrome's ink: the app's style, as every window reads it.
    pub(crate) fn ink(&self, cx: &App) -> Ink {
        crate::theme::current(cx).chrome
    }

    /// The app's style as this window's look resolves it: light or dark as
    /// Settings chose or the window is, on the theme's own background, the
    /// person's `style.json` over it. Bars, menus, notices, the palette and
    /// Settings are then the theme's colours, as the terminal is.
    pub(crate) fn themed_tokens(&self, cx: &App) -> cordis_ui_gpui::Tokens {
        let tokens = crate::theme::resolve(&self.terminal_appearance(), self.window_dark, cx);
        if self.on_phone(cx) { crate::theme::on_phone(tokens) } else { tokens }
    }

    /// Resolves the app's style and sets it ([`cordis_ui_gpui::AppTokens`]):
    /// the one copy, which every window, menu, panel and dialog reads as it
    /// draws. The terminals follow it (`watch_window`).
    pub(crate) fn apply_ink(&mut self, cx: &mut Context<Self>) {
        if self.on_phone(cx) {
            let dark = self.appearance.scheme.is_dark(self.window_dark);
            crate::platform::status_bar(dark);
            // A phone's bars are UIKit's, by design: not a theme's.
            if let Some((_, colors)) = crate::platform::phone_ink(dark, false) {
                self.chrome.update(cx, |view, cx| {
                    view.phone.colors = colors;
                    cx.notify();
                });
                // A plugin's screen is one of the phone's lists, in its colours.
                let bottom = cx.try_global::<ListPhone>().map_or(0.0, |phone| phone.bottom);
                ListPhone { colors, bottom }.set(cx);
            }
        }
        cordis_ui_gpui::AppTokens::set(self.themed_tokens(cx), cx);
        cx.notify();
    }
}

use cordis_ui_gpui::grouped::ListPhone;

fn label_home() -> Option<String> {
    cordis_desktop_core::home::folder().and_then(|path| path.into_os_string().into_string().ok())
}
