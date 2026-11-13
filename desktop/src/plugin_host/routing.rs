//! Finding the terminal a plugin means, and the keys, commands and links
//! that reach a plugin from the window.

use gpui::{AsyncWindowContext, WeakEntity};
use tether_desktop::keys::KeyBinding;
use tether_desktop::split::PaneId;
use tether_plugin::{FocusRequest, Focused, Plugin, TabIndicator, TerminalTarget};
use tokio::sync::oneshot;

use super::surface::shell_directory;
use crate::platform;
use crate::workspace::Desktop;

/// An openable file link and the terminal context from the moment it was picked.
pub(crate) struct FileLink {
    pub(crate) pointed: tether_plugin::Pointed,
    at: Option<tether_plugin::LinkLocation>,
}

pub(crate) struct PluginShortcut {
    pub id: String,
    pub title: String,
    pub defaults: [Option<KeyBinding>; 2],
    plugin: String,
    command: Option<String>,
}

fn plugin_shortcuts(plugin: &dyn Plugin) -> Vec<PluginShortcut> {
    let metadata = plugin.metadata();
    let mut shortcuts = Vec::new();
    if plugin.accessory().is_some() {
        shortcuts.push(PluginShortcut {
            id: format!("plugin.{}.launch", metadata.id),
            title: format!("Open {}", metadata.name),
            defaults: [None, None],
            plugin: metadata.id.clone(),
            command: None,
        });
    }
    shortcuts.extend(plugin.commands().into_iter().map(|command| {
        let binding = command.chord.map(|chord| {
            let modifiers = (u8::from(chord.shift) * KeyBinding::SHIFT)
                | (u8::from(chord.alt) * KeyBinding::ALT)
                | (u8::from(chord.command) * KeyBinding::COMMAND);
            KeyBinding::new(&chord.key, modifiers)
        });
        PluginShortcut {
            id: format!("plugin.{}.command.{}", metadata.id, command.id),
            title: format!("{} · {}", metadata.name, command.title),
            defaults: [binding, None],
            plugin: metadata.id.clone(),
            command: Some(command.id),
        }
    }));
    shortcuts
}

fn open_editor(raw: &str) -> bool {
    let Some(scheme) = raw.split_once("://").map(|(scheme, _)| scheme.to_ascii_lowercase()) else {
        return false;
    };
    matches!(
        scheme.as_str(),
        "vscode" | "vscode-insiders" | "cursor" | "windsurf" | "zed" | "jetbrains"
    ) && platform::open_external(raw)
}

/// A plugin's focus request: a terminal here, one in another app, or an
/// editor's link. `false` when the window is gone.
pub(super) fn answer_find_terminal(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    request: FocusRequest,
    reply: oneshot::Sender<Focused>,
) -> bool {
    let result = this.update_in(cx, |this, window, cx| {
        let terminal = this.find_terminal(&request);
        let found = if let Some(id) = terminal {
            this.focus_terminal(id);
            true
        } else {
            request.target.as_ref().is_some_and(|target| {
                this.local_machine().is_some_and(|host| host == target.host)
                    && platform::apple_service(&serde_json::json!({
                        "action": "focusExternalTerminal",
                        "host": target.host,
                        "terminal": format!("/dev/{}", target.terminal),
                    }))
                    .and_then(Result::ok)
                    .is_some_and(|reply| reply == true)
            })
        };
        if found {
            if this.plugins.popup_anchor.is_none() {
                this.close_inspector(cx);
            }
            if terminal.is_some() {
                window.focus(&this.focus, cx);
            }
            this.sync(cx);
            Focused::Tab
        } else if request.url.as_deref().is_some_and(open_editor) {
            Focused::Url
        } else {
            Focused::None
        }
    });
    let alive = result.is_ok();
    let _ = reply.send(result.unwrap_or(Focused::None));
    alive
}

pub(super) fn answer_focus(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    pane: PaneId,
) -> bool {
    this.update_in(cx, |this, _, cx| {
        this.focus_terminal(pane);
        this.sync(cx);
    })
    .is_ok()
}

/// Another terminal on `pane`'s host, opened as New Tab opens one there.
pub(super) fn answer_new_shell(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    pane: PaneId,
) -> bool {
    this.update_in(cx, |this, window, cx| {
        this.focus_terminal(pane);
        this.open(None, window, cx);
        this.sync(cx);
    })
    .is_ok()
}

/// `pane`'s own name, as Rename Terminal gives it.
pub(super) fn answer_rename(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    pane: PaneId,
    name: &str,
) -> bool {
    this.update_in(cx, |this, _, cx| {
        this.pin_name(pane, name);
        this.sync(cx);
    })
    .is_ok()
}

impl Desktop {
    pub(crate) fn plugin_shortcuts(&self) -> Vec<PluginShortcut> {
        self.plugins
            .registry
            .plugins()
            .iter()
            .flat_map(|plugin| plugin_shortcuts(&**plugin))
            .collect()
    }

    /// Brings `id` forward, on its own host when that is not the current one.
    pub(crate) fn focus_terminal(&mut self, id: PaneId) {
        let Some(host) = self.host_of.get(&id).cloned() else { return };
        if host != self.current {
            if let Some(shown) = self.shown() {
                self.last_by_host.insert(self.current.clone(), shown);
            }
            self.current = host;
        }
        self.workspaces = self.workspaces.selecting(id);
    }

    fn terminal_machine(&self, id: PaneId) -> Option<&str> {
        if !self.is_live(id) {
            return None;
        }
        let host_id = self.host_of.get(&id)?;
        let host = self.hosts.iter().find(|host| &host.id == host_id)?;
        if host.is_local() { self.local_machine() } else { Some(&host.hostname) }
    }

    pub(crate) fn plugin_indicator(&self, pane: PaneId) -> Option<TabIndicator> {
        let machine = self.terminal_machine(pane)?;
        let tty = self.panes.get(&pane)?.session.terminal_name();
        let targets: Vec<_> = tty
            .into_iter()
            .chain(self.plugins.attachments.shown_terminals(pane))
            .map(|tty| TerminalTarget::new(machine, &tty))
            .collect();
        self.plugins
            .registry
            .plugins()
            .iter()
            .filter(|plugin| self.plugins.is_enabled(&plugin.metadata().id))
            .find_map(|plugin| targets.iter().find_map(|target| plugin.tab_indicator(target)))
    }

    fn find_terminal(&self, request: &FocusRequest) -> Option<PaneId> {
        if let Some(target) = &request.target {
            let mut candidates: Vec<_> = self
                .panes
                .keys()
                .copied()
                .filter(|id| {
                    self.terminal_machine(*id)
                        .is_some_and(|host| host.eq_ignore_ascii_case(&target.host))
                })
                .collect();
            candidates.sort_unstable();
            if let Some(id) = candidates.iter().copied().find(|id| {
                self.panes[id]
                    .session
                    .terminal_name()
                    .is_some_and(|tty| TerminalTarget::new(&target.host, &tty) == *target)
            }) {
                return Some(id);
            }
            if let Some(id) = candidates
                .into_iter()
                .find(|id| self.plugins.attachments.claim_terminal(*id, &target.terminal))
            {
                return Some(id);
            }
        }
        let directory = std::path::Path::new(request.directory.as_deref()?);
        self.panes
            .keys()
            .copied()
            .filter(|id| {
                self.is_live(*id)
                    && self
                        .host_of
                        .get(id)
                        .is_some_and(|host| host == tether_desktop::hosts::LOCAL_ID)
                    && self.panes[id]
                        .directory
                        .as_deref()
                        .is_some_and(|path| std::path::Path::new(path) == directory)
            })
            .min_by_key(|id| (Some(*id) != self.shown(), *id))
    }

    /// The first enabled plugin whose chord is this key and whose attachment offers it.
    pub(crate) fn plugin_chord(
        &self,
        pane: Option<PaneId>,
        chord: &KeyBinding,
    ) -> Option<(String, Option<String>)> {
        for plugin in self.plugins.enabled() {
            let plugin_id = plugin.metadata().id;
            let attachment = pane.and_then(|pane| self.plugins.attachments.get(pane, &plugin_id));
            let status_panel = cfg!(target_os = "macos") && plugin.contributes_status_bar();
            if attachment.is_none() && !status_panel {
                continue;
            }
            let offered = attachment.map_or_else(Vec::new, |attachment| attachment.commands());
            for shortcut in plugin_shortcuts(&*plugin) {
                if self
                    .bindings
                    .assigned(&shortcut.id, shortcut.defaults)
                    .iter()
                    .flatten()
                    .any(|binding| binding == chord)
                    && shortcut
                        .command
                        .as_ref()
                        .is_none_or(|command| offered.iter().any(|offer| &offer.id == command))
                {
                    return Some((shortcut.plugin, shortcut.command));
                }
            }
        }
        None
    }

    pub(crate) fn run_plugin_command(&mut self, pane: PaneId, plugin: &str, id: &str) {
        if let Some(attachment) = self.plugins.attachments.get_mut(pane, plugin) {
            attachment.command(id);
        }
    }

    pub(crate) fn command_offers(
        &self,
        pane: PaneId,
    ) -> Vec<tether_desktop::tab_menu::CommandOffer> {
        self.plugins
            .attachments
            .commands(pane)
            .into_iter()
            .map(|(plugin, offer)| tether_desktop::tab_menu::CommandOffer {
                plugin,
                id: offer.id,
                title: offer.title,
            })
            .collect()
    }

    pub(crate) fn file_link(
        &self,
        pane: PaneId,
        link: &tether_ffi::TerminalLink,
    ) -> Option<FileLink> {
        let path = tether_desktop::links::file_path(link)?;
        let pane = self.panes.get(&pane)?;
        let (directory, at) = if path.starts_with('/') || path == "~" || path.starts_with("~/") {
            (None, None)
        } else {
            (shell_directory(&pane.session), pane.link_location(link))
        };
        Some(FileLink { pointed: tether_plugin::Pointed { path, directory }, at })
    }

    /// The path under the pointer, with the action chosen by the menu or ⌘-click.
    pub(crate) fn open_printed_path(
        &mut self,
        pane: PaneId,
        link: FileLink,
        choice: Option<(String, String)>,
    ) {
        let FileLink { pointed, at } = link;
        let choice = choice.or_else(|| {
            let actions = self.plugins.link_actions(pane, &pointed);
            let (plugin, action) = actions
                .iter()
                .find(|(_, action)| action.id == "open")
                .or_else(|| actions.first())?;
            Some((plugin.clone(), action.id.clone()))
        });
        let Some((plugin, action)) = choice else { return };
        self.plugins.attachments.open_link(pane, &plugin, &action, pointed, at.as_ref());
    }
}
