//! The workspace on a phone (`cordis_ui::phone`): the same terminals, hosts
//! and commands, one screen at a time. What a phone's chrome sends is the
//! window's chrome's events and the command table's commands; this is only
//! which screen is up, the key bar, and what the screen's bars are told.

use cordis_core::terminal::{Key, Modifiers};
use cordis_desktop_core::settings::{Page as SettingsPage, Route};
use cordis_desktop_core::split::PaneId;
use cordis_ui::phone::{BarKey, COMMANDS, DESTRUCTIVE, Held, Insets, NEW_TERMINAL, Screen};
use cordis_ui_gpui::Mark;
use cordis_ui_gpui::grouped::ListPhone;
use cordis_ui_gpui::{ChromeEvent, HostAction, PhoneCommand, TerminalChoice, TerminalGroup};
use gpui::{Context, Window};

use super::Desktop;
use crate::commands::{self, Command};
use crate::hosting::Stage;

impl Desktop {
    /// Whether the window is laid out as a phone's screen.
    pub(crate) fn on_phone(&self, cx: &gpui::App) -> bool {
        self.chrome.read(cx).phone().is_some()
    }

    /// A press on a phone's chrome that the window's chrome has no word
    /// for. `false` for every other event, which goes on as the window's.
    pub(super) fn phone_event(
        &mut self,
        event: &ChromeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match event {
            ChromeEvent::Back => self.show_hosts(window, cx),
            ChromeEvent::Command(id) => {
                if let Some(command) = commands::by_id(id) {
                    self.perform(command, window, cx);
                }
            }
            ChromeEvent::Key(key) => self.bar_key(*key, window, cx),
            ChromeEvent::Sync => self.sync_library(cx),
            ChromeEvent::HostAction(index, action) => self.host_action(*index, *action, window, cx),
            ChromeEvent::ShowTerminal(key) => {
                self.show_pane(PaneId(*key), cx);
                self.show_terminal(window, cx);
            }
            ChromeEvent::TerminalMenu(pick) => self.phone_menu_pick(*pick, window, cx),
            ChromeEvent::ClosePlugin => {
                self.close_inspector(cx);
                self.sync_plugins(cx);
            }
            _ => return false,
        }
        true
    }

    /// A terminal on any host, chosen from a phone's title: its host becomes
    /// the current one, and it is shown.
    pub(super) fn show_pane(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        let Some(host) = self.terminals.host(pane).map(str::to_owned) else { return };
        self.move_to_host(host);
        self.workspaces = self.workspaces.selecting(pane);
        self.sync(cx);
    }

    /// What a host row's menu or swipe asked for. A host is managed on its
    /// one page in Settings; deleting it asks first, in the same words.
    fn host_action(
        &mut self,
        index: usize,
        action: HostAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.picker_ids.get(index).cloned() else { return };
        match action {
            HostAction::Connect => {
                self.choose_host(&id, window, cx);
                self.show_terminal(window, cx);
            }
            HostAction::Identity | HostAction::Edit => {
                let page = SettingsPage::Host(id);
                self.open_settings(Some(Route::showing(Some(page))), cx);
            }
            HostAction::Delete => self.ask_delete_host(id, cx),
        }
    }

    /// "Delete <name>?" over the host list; Delete takes the host, and its
    /// secrets, out of the library on every device.
    fn ask_delete_host(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(name) =
            self.hosts.iter().find(|host| host.id == id).map(|host| host.display_name())
        else {
            return;
        };
        let dialog = crate::host_library::delete_question(&name);
        let asker = self.asker(None);
        cx.spawn(async move |this, cx| {
            let Some(reply) = asker.ask(dialog.clone()).await else { return };
            if !dialog.affirms(&reply) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = this.delete_host(&id, cx) {
                    let notice = cordis_desktop_core::dialog::Dialog::notice(
                        format!("Could Not Delete {name}"),
                        error,
                    );
                    this.tell(notice, cx);
                }
            });
        })
        .detach();
    }

    /// Every terminal open, by host, in the order each host's first was
    /// opened: on a phone the title's menu is the only way back to one
    /// running somewhere else.
    pub(super) fn terminal_groups(&self) -> Vec<TerminalGroup> {
        let shown = self.shown();
        let mut groups: Vec<(Option<String>, TerminalGroup)> = Vec::new();
        for pane in self.workspaces.strip() {
            let host = self.terminals.host(pane).map(str::to_owned);
            let choice = TerminalChoice {
                key: pane.0,
                title: self.title_of(pane).unwrap_or_default(),
                current: shown == Some(pane),
                offline: matches!(self.terminals.stage(pane), Some(Stage::Ended | Stage::Down(_))),
            };
            match groups.iter_mut().find(|(id, _)| *id == host) {
                Some((_, group)) => group.terminals.push(choice),
                None => groups.push((
                    host,
                    TerminalGroup { host: self.host_name(pane), terminals: vec![choice] },
                )),
            }
        }
        groups.into_iter().map(|(_, group)| group).collect()
    }

    /// After a chrome event: a terminal chosen or opened is shown full
    /// screen, and with none left the host list is.
    pub(crate) fn follow_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.on_phone(cx) {
            return;
        }
        let screen = self.chrome.read(cx).phone().map(|phone| phone.screen);
        if screen == Some(Screen::Terminal) && self.shown().is_none() {
            self.show_hosts(window, cx);
        }
    }

    /// A pinch on a phone: the text steps while a terminal is what is shown.
    pub(crate) fn pinched(&mut self, step: i8, cx: &mut Context<Self>) {
        let screen = self.chrome.read(cx).phone().map(|phone| phone.screen);
        if screen == Some(Screen::Terminal) {
            self.step_text_size(Some(step), cx);
        }
    }

    /// A host, a terminal, or a new terminal was chosen on a phone.
    pub(crate) fn show_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown().is_none() || !self.on_phone(cx) {
            return;
        }
        self.chrome.update(cx, |view, cx| view.show_screen(Screen::Terminal, cx));
        crate::platform::hold_dialogs(self.chrome.read(cx).stack_settles_in());
        window.request_virtual_keyboard();
    }

    /// Back to the hosts: the terminal keeps running, as popping the
    /// navigation stack left it.
    fn show_hosts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A search is the terminal's: leaving it ends one.
        self.stop_finding(cx);
        window.dismiss_virtual_keyboard();
        self.chrome.update(cx, |view, cx| view.show_screen(Screen::Hosts, cx));
        crate::platform::hold_dialogs(self.chrome.read(cx).stack_settles_in());
    }

    /// A key from the bar, to the terminal in front as if typed there.
    fn bar_key(&mut self, key: BarKey, window: &mut Window, cx: &mut Context<Self>) {
        if key == BarKey::Keyboard {
            if self.chrome.read(cx).phone().is_some_and(|phone| phone.keyboard) {
                window.dismiss_virtual_keyboard();
            } else {
                window.request_virtual_keyboard();
            }
            return;
        }
        let Some(view) =
            self.shown().and_then(|id| self.terminals.live(id)).map(|pane| pane.view.clone())
        else {
            return;
        };
        // After this update: a key is routed back through the workspace
        // (`route_input`), which is the entity updating now.
        cx.defer(move |cx| {
            view.update(cx, |view, cx| match terminal_key(key) {
                Some((key, modifiers)) => view.press_key(key, modifiers, cx),
                None => view.latch(latch(key), cx),
            })
        });
    }

    /// The latches the terminal in front holds, lit on the bar.
    pub(super) fn show_latch(&self, latched: Modifiers, cx: &mut Context<Self>) {
        let held = Held { control: latched.control, option: latched.alt };
        self.chrome.update(cx, |view, cx| {
            if view.phone.held != held {
                view.phone.held = held;
                cx.notify();
            }
        });
    }

    /// The system's insets and the keyboard, as the phone's layout reads them.
    pub(crate) fn size_phone(&self, window: &Window, cx: &mut Context<Self>) {
        let insets = window.insets();
        let effective = insets.effective();
        let keyboard = f32::from(insets.ime.bottom) > 0.0;
        let insets = Insets {
            top: effective.top.into(),
            right: effective.right.into(),
            bottom: effective.bottom.into(),
            left: effective.left.into(),
        };
        let motion = !crate::platform::reduce_motion();
        let hardware_keyboard = crate::platform::hardware_keyboard();
        // A plugin's screen keeps its foot clear of the home indicator.
        if self.on_phone(cx) {
            let colors = cx.try_global::<ListPhone>().map(|phone| phone.colors).unwrap_or_default();
            ListPhone { colors, bottom: insets.bottom }.set(cx);
        }
        self.chrome.update(cx, |view, _| {
            if let cordis_ui::Form::Phone(phone) = &mut view.workspace.form {
                phone.insets = insets;
                phone.keyboard = keyboard;
                phone.hardware_keyboard = hardware_keyboard;
            }
            view.phone.motion = motion;
        });
    }

    /// The ⋯ menu and the title's last row, as the command table names
    /// them, with what applies to the terminal in front enabled.
    pub(super) fn phone_commands(
        &self,
        mark: Option<Mark>,
    ) -> (Vec<Vec<PhoneCommand>>, Option<PhoneCommand>) {
        let shown = self.shown().is_some();
        let down = matches!(mark, Some(Mark::Reconnect | Mark::Disconnected | Mark::Ended));
        let keeping = self.background.keeping();
        let can_keep = self.can_keep();
        let entry = |id: &'static str| {
            let command = commands::by_id(id)?;
            let enabled = match command {
                Command::ManageHosts | Command::NewTab => true,
                Command::Reconnect => down,
                Command::KeepInBackground => can_keep,
                _ => shown,
            };
            // On a phone a tab is one terminal, and Close needs no object.
            let title = match command {
                Command::NewTab => "New Terminal".to_owned(),
                _ if id == DESTRUCTIVE => "Close".to_owned(),
                Command::KeepInBackground if keeping => "Stop Keeping in Background".to_owned(),
                _ => commands::title(command).to_owned(),
            };
            Some(PhoneCommand { id, title, enabled, destructive: id == DESTRUCTIVE })
        };
        let sections = COMMANDS
            .iter()
            .map(|section| section.iter().filter_map(|id| entry(id)).collect())
            .collect();
        (sections, entry(NEW_TERMINAL))
    }
}

/// The key the terminal is sent for a bar key, and what is held with it;
/// `None` for a latch.
fn terminal_key(key: BarKey) -> Option<(Key, Modifiers)> {
    if let Some(character) = key.character() {
        return Some((Key::Char(character), Modifiers::NONE));
    }
    Some(match key {
        BarKey::Escape => (Key::Escape, Modifiers::NONE),
        BarKey::Tab => (Key::Tab, Modifiers::NONE),
        BarKey::BackTab => (Key::Tab, Modifiers::shift()),
        BarKey::Left => (Key::Left, Modifiers::NONE),
        BarKey::Down => (Key::Down, Modifiers::NONE),
        BarKey::Up => (Key::Up, Modifiers::NONE),
        BarKey::Right => (Key::Right, Modifiers::NONE),
        _ => return None,
    })
}

/// What a latch holds: Option is Meta, as on a Mac keyboard.
fn latch(key: BarKey) -> Modifiers {
    match key {
        BarKey::Control => Modifiers::control(),
        BarKey::Option => Modifiers::alt(),
        _ => Modifiers::NONE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bar_key_is_a_key_a_latch_or_the_keyboard() {
        for key in BarKey::ROW {
            let sent = terminal_key(key).is_some();
            let held = latch(key) != Modifiers::NONE;
            assert_eq!(sent as u8 + held as u8 + (key == BarKey::Keyboard) as u8, 1, "{key:?}");
            assert_eq!(held, key.latches());
        }
    }

    #[test]
    fn every_phone_command_is_in_the_command_table() {
        for id in COMMANDS.iter().flat_map(|section| section.iter()).chain([&NEW_TERMINAL]) {
            assert!(commands::by_id(id).is_some(), "{id}");
        }
    }
}
