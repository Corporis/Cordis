//! The two menus a terminal has, where they open, and what
//! their items do. A chip's: a right click, or a second click on the
//! selected chip. The terminal's: a right click on it
//! when no program has the mouse, or with Shift.

use cordis_core::terminal::Link;
use cordis_desktop_core::split::PaneId;
use cordis_desktop_core::tab_menu::{self, Choice, Menu, Terminals};
use cordis_view::links;
use gpui::{ClipboardItem, Context, Pixels, Point, Window};

use crate::platform;
use crate::plugin_host::FileLink;
use crate::workspace::Desktop;
use cordis_desktop_core::tab_menu::Entry;
use cordis_ui_gpui::{MenuItem, Pick};

pub(crate) struct MenuLink {
    link: Link,
    file: Option<FileLink>,
}

/// What a terminal's menu is made of, while the system is asked for its part.
struct TerminalMenu {
    id: PaneId,
    link: Option<MenuLink>,
    files: Vec<tab_menu::FileOffer>,
    system: Vec<tab_menu::SystemOffer>,
}

fn is_web(link: Option<&MenuLink>) -> bool {
    link.is_some_and(|link| links::web_address(&link.link).is_some())
}

/// A terminal's menu open on a phone's screen: what its answers mean,
/// for the terminal it was opened on.
pub(crate) struct PhoneMenu {
    menu: Menu,
    id: PaneId,
    link: Option<MenuLink>,
}

impl Terminals for Desktop {
    fn menu_title(&self, id: PaneId) -> String {
        let state = self.terminals.stage(id).map_or("Connecting", crate::hosting::Stage::name);
        format!("{} — {state}", self.title_of(id).unwrap_or_default())
    }

    /// A split opens another terminal beside this one: on this machine
    /// always, on another only while this one is connected (`canPerform`).
    fn can_split(&self, id: PaneId) -> bool {
        self.is_live(id) || self.terminals.host(id) == Some(cordis_desktop_core::hosts::LOCAL_ID)
    }

    fn can_rename(&self) -> bool {
        true
    }
}

impl Desktop {
    pub(crate) fn open_tab_menu(
        &mut self,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_tab_menu_at(id, window.mouse_position(), window, cx);
    }

    pub(crate) fn open_tab_menu_at(
        &mut self,
        id: PaneId,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let commands = self.command_offers(id);
        let menu = tab_menu::tab_menu(&self.workspaces, id, self, &commands);
        self.show_menu(menu, id, None, at, window, cx);
    }

    /// `link` is the link under the pointer. A web address adds Open and Copy.
    /// A path adds what the plugins offer for it, and Copy.
    pub(crate) fn open_terminal_menu(
        &mut self,
        id: PaneId,
        link: Option<Link>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminal_menu_at(id, link, window.mouse_position(), window, cx);
    }

    #[cfg(windows)]
    pub(crate) fn open_keyboard_terminal_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.shown() else { return };
        let Some(pane) = self.terminals.live(id) else { return };
        let at = pane.view.read(cx).keyboard_menu_position();
        self.terminal_menu_at(id, None, at, window, cx);
    }

    fn terminal_menu_at(
        &mut self,
        id: PaneId,
        link: Option<Link>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link = link.map(|link| MenuLink { file: self.file_link(id, &link, cx), link });
        let files = link
            .as_ref()
            .and_then(|link| link.file.as_ref())
            .map(|file| self.file_offers(id, &file.pointed))
            .unwrap_or_default();
        if self.on_phone(cx) {
            let menu =
                tab_menu::phone_menu(&self.workspaces, id, self, is_web(link.as_ref()), &files);
            self.show_phone_menu(PhoneMenu { menu, id, link }, window, cx);
            return;
        }
        // Asking the system validates the bar's items, which borrows the app:
        // only a task, holding no borrow of it, may ask.
        cx.spawn_in(window, async move |this, cx| {
            let system = platform::system_offers();
            let _ = this.update_in(cx, |this, window, cx| {
                this.show_terminal_menu(TerminalMenu { id, link, files, system }, at, window, cx);
            });
        })
        .detach();
    }

    fn show_terminal_menu(
        &mut self,
        asked: TerminalMenu,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let TerminalMenu { id, link, files, system } = asked;
        let commands = self.command_offers(id);
        let offers = tab_menu::TerminalOffers {
            selection: self
                .terminals
                .live(id)
                .is_some_and(|pane| pane.view.read(cx).copy().is_some()),
            clipboard: self.is_live(id) && cx.read_from_clipboard().is_some(),
            web: is_web(link.as_ref()),
            files: &files,
            commands: &commands,
            system: &system,
        };
        let menu = tab_menu::terminal_menu(&self.workspaces, id, self, &offers);
        self.show_menu(menu, id, link, at, window, cx);
    }

    /// The menu as a phone draws it, where the finger is: select, copy and
    /// paste first, then the terminal's own entries — its terminals are the
    /// title's, and it has no splits.
    fn show_phone_menu(&mut self, pending: PhoneMenu, window: &mut Window, cx: &mut Context<Self>) {
        let selected =
            self.terminals.live(pending.id).is_some_and(|pane| pane.view.read(cx).copy().is_some());
        let item = |title: &str, symbol: &str, enabled: bool, pick: Pick| MenuItem {
            title: title.into(),
            symbol: Some(symbol.into()),
            enabled,
            checked: false,
            destructive: false,
            pick,
        };
        let mut sections = vec![vec![
            item("Select Text", "text.cursor", true, Pick::SelectText),
            item("Select Line", "text.alignleft", true, Pick::SelectLine),
            item("Copy", "doc.on.doc", selected, Pick::Copy),
            item("Paste", "doc.on.clipboard", cx.read_from_clipboard().is_some(), Pick::Paste),
        ]];
        sections.extend(phone_sections(&pending.menu));
        let y = f32::from(window.mouse_position().y);
        self.phone_menu = Some(pending);
        self.chrome.update(cx, |view, cx| view.show_terminal_menu(y, sections, cx));
    }

    /// An item of the phone's terminal menu: the same as the window's.
    pub(crate) fn phone_menu_pick(
        &mut self,
        pick: Pick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(PhoneMenu { menu, id, link }) = self.phone_menu.take() else { return };
        match pick {
            Pick::SelectText | Pick::SelectLine => {
                if let Some(pane) = self.terminals.live(id) {
                    pane.view.update(cx, |view, _| view.select_held(pick == Pick::SelectLine));
                }
            }
            Pick::Copy => self.perform(crate::commands::Command::Copy, window, cx),
            Pick::Paste => self.perform(crate::commands::Command::Paste, window, cx),
            Pick::Entry(answer) => {
                let Some(choice) = menu.choice(answer) else { return };
                let picked = match choice {
                    Choice::Plugin(index) => menu.plugin(index),
                    Choice::Link(index) => menu.file(index),
                    _ => None,
                };
                self.choose(id, choice, picked, link, window, cx);
            }
        }
    }

    /// What the plugins on `id` will do with `path`, in registration order.
    fn file_offers(
        &self,
        id: PaneId,
        pointed: &cordis_plugin::Pointed,
    ) -> Vec<tab_menu::FileOffer> {
        self.plugins
            .link_actions(id, pointed)
            .into_iter()
            .map(|(plugin, action)| tab_menu::FileOffer {
                plugin,
                id: action.id,
                title: action.title,
            })
            .collect()
    }

    fn show_menu(
        &mut self,
        menu: Menu,
        id: PaneId,
        link: Option<MenuLink>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(any(windows, target_os = "macos"))]
        let reply = crate::choice_menu::Anchor::at(at).show(&menu.entries, window, cx);
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = at;
        cx.spawn_in(window, async move |this, cx| {
            #[cfg(any(windows, target_os = "macos"))]
            let answer = reply.await.ok();
            #[cfg(not(any(windows, target_os = "macos")))]
            let answer = platform::menu(&menu.entries);
            let Some(choice) = answer.and_then(|answer| menu.choice(answer)) else {
                return;
            };
            // The system's own item, picked once the menu has given the
            // keyboard back to the terminal it was opened on.
            if let Choice::System(index) = choice {
                // Outside any update, as `system_offers` is asked.
                if let Some(path) = menu.system(index).filter(|_| this.upgrade().is_some()) {
                    platform::perform_system_offer(path);
                }
                return;
            }
            let picked = match choice {
                Choice::Plugin(index) => menu.plugin(index),
                Choice::Link(index) => menu.file(index),
                _ => None,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.choose(id, choice, picked, link, window, cx)
            });
        })
        .detach();
    }

    pub(crate) fn choose(
        &mut self,
        id: PaneId,
        choice: Choice,
        picked: Option<(String, String)>,
        link: Option<MenuLink>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = self.workspaces.containing(id).map(|page| page.id);
        match choice {
            Choice::NewTerminal => {
                self.workspaces = self.workspaces.selecting(id);
                self.open(page, window, cx);
            }
            Choice::NewTab => self.open(None, window, cx),
            Choice::Select(other) => self.workspaces = self.workspaces.selecting(other),
            Choice::Split(direction) => {
                self.workspaces = self.workspaces.selecting(id);
                self.split(direction, window, cx);
            }
            Choice::JoinSplits => {
                if let Some(page) = page {
                    self.workspaces = self.workspaces.joining(page);
                }
            }
            Choice::Rename => self.begin_rename(id, window, cx),
            Choice::Close => self.request_close(id, window, cx),
            Choice::OpenLink => {
                if let Some(address) = link.as_ref().and_then(|link| links::web_address(&link.link))
                {
                    cx.open_url(address);
                }
            }
            Choice::CopyLink => {
                if let Some(link) = link {
                    cx.write_to_clipboard(ClipboardItem::new_string(link.link.text));
                }
            }
            Choice::CopySelection => {
                if let Some(text) =
                    self.terminals.live(id).and_then(|pane| pane.view.read(cx).copy())
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            Choice::Paste => {
                if self.is_live(id) {
                    self.select(id, cx);
                    self.paste(window, cx);
                }
            }
            Choice::Plugin(_) => {
                if let Some((plugin, command)) = picked {
                    self.run_plugin_command(id, &plugin, &command);
                }
            }
            Choice::Link(_) => {
                if let (Some(file), Some(picked)) = (link.and_then(|link| link.file), picked) {
                    self.open_printed_path(id, file, Some(picked));
                }
            }
            // Picked where the menu answered (`show_menu`).
            Choice::System(_) => {}
        }
        self.sync(cx);
    }
}

/// `menu`'s entries as a phone's sections: each run between separators one
/// section. Submenus, splits and the second way to a new terminal are left
/// out — a phone shows one terminal, switched from its title.
fn phone_sections(menu: &Menu) -> Vec<Vec<MenuItem>> {
    let mut sections: Vec<Vec<MenuItem>> = vec![Vec::new()];
    for entry in &menu.entries {
        match entry {
            Entry::Separator => sections.push(Vec::new()),
            Entry::Submenu { .. } => {}
            Entry::Item { title, enabled, checked, choice } => {
                let Some(kind) = menu.choice(*choice) else { continue };
                let (title, symbol, destructive) = match kind {
                    // No splits on a phone, and a plugin's commands are on
                    // its own page; what a link offers stays.
                    Choice::Split(_)
                    | Choice::JoinSplits
                    | Choice::Select(_)
                    | Choice::NewTerminal
                    | Choice::CopySelection
                    | Choice::Paste
                    | Choice::Plugin(_)
                    | Choice::System(_) => {
                        continue;
                    }
                    Choice::NewTab => ("New Terminal".to_owned(), Some("plus"), false),
                    Choice::Rename => (title.clone(), Some("pencil"), false),
                    Choice::Close => ("Close Terminal".to_owned(), Some("xmark"), true),
                    Choice::OpenLink => (title.clone(), Some("safari"), false),
                    Choice::CopyLink => ("Copy Link".to_owned(), Some("link"), false),
                    Choice::Link(_) => (title.clone(), None, false),
                };
                if let Some(section) = sections.last_mut() {
                    section.push(MenuItem {
                        title,
                        symbol: symbol.map(str::to_owned),
                        enabled: *enabled,
                        checked: *checked,
                        destructive,
                        pick: Pick::Entry(*choice),
                    });
                }
            }
        }
    }
    sections.retain(|section| !section.is_empty());
    sections
}

#[cfg(test)]
mod phone_tests {
    use super::*;

    struct Two;

    impl Terminals for Two {
        fn menu_title(&self, id: PaneId) -> String {
            format!("Terminal {}", id.0)
        }
        fn can_rename(&self) -> bool {
            true
        }
        fn can_split(&self, _: PaneId) -> bool {
            true
        }
    }

    #[test]
    fn a_phone_menu_is_new_rename_and_close() {
        let state = cordis_desktop_core::workspaces::Workspaces::default()
            .adopting(PaneId(1), None)
            .splitting(PaneId(1), PaneId(2), cordis_desktop_core::split::Direction::Right);
        let menu = tab_menu::phone_menu(&state, PaneId(1), &Two, false, &[]);
        let sections = phone_sections(&menu);
        let titles: Vec<&str> = sections.iter().flatten().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, ["New Terminal", "Rename Terminal", "Close Terminal"]);
        let close = sections.iter().flatten().find(|item| item.title == "Close Terminal").unwrap();
        assert!(close.destructive);
        // Every pick is an answer the menu knows.
        for item in sections.iter().flatten() {
            let Pick::Entry(answer) = item.pick else { panic!("{item:?}") };
            assert!(menu.choice(answer).is_some());
        }
    }
}
