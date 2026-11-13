//! The two menus a terminal has, opened as the Mac app opens them, and what
//! their items do. A chip's: a right click, or a second click on the
//! selected chip (`handleTabClick`). The terminal's: a right click on it
//! when no program has the mouse, or with Shift (`KeyCaptureView.menu`).

use gpui::{ClipboardItem, Context, Window};
use tether_desktop::links;
use tether_desktop::split::PaneId;
use tether_desktop::tab_menu::{self, Choice, Menu, Terminals};
use tether_ffi::TerminalLink;

use crate::platform;
use crate::plugin_host::FileLink;
use crate::workspace::Desktop;

struct MenuLink {
    link: TerminalLink,
    file: Option<FileLink>,
}

impl Terminals for Desktop {
    fn menu_title(&self, id: PaneId) -> String {
        let state = self.stages.get(&id).map_or("Connecting", crate::hosting::Stage::name);
        format!("{} — {state}", self.titles.get(&id).cloned().unwrap_or_default())
    }

    /// A split opens another terminal beside this one: on this machine
    /// always, on another only while this one is connected (`canPerform`).
    fn can_split(&self, id: PaneId) -> bool {
        self.is_live(id)
            || self.host_of.get(&id).is_some_and(|host| host == tether_desktop::hosts::LOCAL_ID)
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
        let commands = self.command_offers(id);
        let menu = tab_menu::tab_menu(&self.workspaces, id, self, &commands);
        self.show_menu(menu, id, None, window, cx);
    }

    /// `link` is the link under the pointer. A web address adds Open and Copy.
    /// A path adds what the plugins offer for it, and Copy.
    pub(crate) fn open_terminal_menu(
        &mut self,
        id: PaneId,
        link: Option<TerminalLink>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link = link.map(|link| MenuLink { file: self.file_link(id, &link), link });
        let web = link.as_ref().is_some_and(|link| links::web_address(&link.link).is_some());
        let files = link
            .as_ref()
            .and_then(|link| link.file.as_ref())
            .map(|file| self.file_offers(id, &file.pointed))
            .unwrap_or_default();
        let commands = self.command_offers(id);
        let menu = tab_menu::terminal_menu(&self.workspaces, id, self, web, &files, &commands);
        self.show_menu(menu, id, link, window, cx);
    }

    /// What the plugins on `id` will do with `path`, in registration order.
    fn file_offers(
        &self,
        id: PaneId,
        pointed: &tether_plugin::Pointed,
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Opened from a task, not this handler: the menu's tracking loop
        // delivers events while it runs, and GPUI is mid-dispatch here.
        cx.spawn_in(window, async move |this, cx| {
            let Some(choice) = platform::menu(&menu.entries).and_then(|answer| menu.choice(answer))
            else {
                return;
            };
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

    fn choose(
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
        }
        self.sync(cx);
    }
}
