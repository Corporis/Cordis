//! Finding the terminal a plugin means, and the keys, commands and links
//! that reach a plugin from the window.

use cordis_desktop_core::keys::KeyBinding;
use cordis_desktop_core::split::PaneId;
use cordis_plugin::{BoxFuture, FocusRequest, Focused, Plugin, TabIndicator, TerminalTarget};
use gpui::{AsyncWindowContext, WeakEntity};
use tokio::sync::oneshot;

use super::surface::{shell_directory, terminal_directory};
use crate::platform;
use crate::workspace::Desktop;

/// An openable file link and the terminal context from the moment it was picked.
pub(crate) struct FileLink {
    pub(crate) pointed: cordis_plugin::Pointed,
    at: Option<cordis_plugin::LinkLocation>,
}

/// Where the view found a link, as the plugin contract carries it.
fn link_location(place: Option<cordis_view::LinkPlace>) -> Option<cordis_plugin::LinkLocation> {
    let place = place?;
    Some(cordis_plugin::LinkLocation {
        row: place.row,
        column: place.column,
        fragment: place.fragment,
        alternate_screen: place.alternate_screen,
    })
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

/// A plugin's focus request: a terminal here, or an editor's link. `false`
/// when the window is gone.
pub(super) fn answer_find_terminal(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    request: FocusRequest,
    reply: oneshot::Sender<Focused>,
) -> bool {
    let result = this.update_in(cx, |this, window, cx| {
        if let Some(id) = this.find_terminal(&request) {
            this.focus_terminal(id);
            if this.plugins.popup_anchor.is_none() {
                this.close_inspector(cx);
            }
            window.focus(&this.focus, cx);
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

/// A plugin's word on a link `pane` opened, shown by the press.
pub(super) fn answer_link_note(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    pane: PaneId,
    note: String,
) -> bool {
    this.update_in(cx, |this, _, cx| {
        if let Some(live) = this.terminals.live(pane) {
            live.view.update(cx, |view, cx| view.show_note(note, cx));
        }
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

/// How tab marks, tab symbols, row landing and tmux's pane claim name a
/// terminal's machine (`.claude/notes/web-plugin-host.md`, revised
/// 2026-11-03): a local shell's is this Mac's Bonjour name; a remote one's
/// is the ssh target it was opened with — the saved host's label, its
/// `~/.ssh/config` Host alias, else its address. Never the far side's own
/// `hostname`.
/// This machine by the name its own tools give it — however it is reached,
/// its own shell or This Mac's login — and any other host by its name.
fn machine_name(host: &cordis_desktop_core::hosts::Host, local: Option<&str>) -> Option<String> {
    if host.is_this_machine() { local.map(str::to_owned) } else { Some(host.display_name()) }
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
        let Some(host) = self.terminals.host(id).map(str::to_owned) else { return };
        if host != self.current {
            self.move_to_host(host);
        }
        self.workspaces = self.workspaces.selecting(id);
    }

    /// The machine a live terminal runs on, named one way (`machine_name`).
    fn terminal_machine(&self, id: PaneId) -> Option<String> {
        if !self.is_live(id) {
            return None;
        }
        let host_id = self.terminals.host(id)?;
        let host = self.hosts.iter().find(|host| host.id == host_id)?;
        machine_name(host, self.local_machine())
    }

    fn shell_target(&self, pane: PaneId, machine: &str) -> Option<TerminalTarget> {
        let session = &self.terminals.live(pane)?.session;
        let tty = session
            .terminal_name()
            .map(str::to_owned)
            .or_else(|| self.plugins.shell_ttys.known(pane, session.id()))?;
        Some(TerminalTarget::new(machine, &tty))
    }

    pub(crate) fn plugin_indicator(&self, pane: PaneId) -> Option<TabIndicator> {
        let machine = self.terminal_machine(pane)?;
        let targets: Vec<_> = self
            .shell_target(pane, &machine)
            .into_iter()
            .chain(
                self.plugins
                    .attachments
                    .shown_terminals(pane)
                    .map(|tty| TerminalTarget::new(&machine, &tty)),
            )
            .collect();
        self.plugins
            .registry
            .plugins()
            .iter()
            .filter(|plugin| self.plugins.is_enabled(&plugin.metadata().id))
            .find_map(|plugin| targets.iter().find_map(|target| plugin.tab_indicator(target)))
    }

    pub(crate) fn find_terminal(&self, request: &FocusRequest) -> Option<PaneId> {
        if let Some(target) = &request.target {
            let mut candidates: Vec<_> = self
                .terminals
                .lives()
                .map(|(id, _)| id)
                .filter(|id| {
                    self.terminal_machine(*id)
                        .is_some_and(|host| host.eq_ignore_ascii_case(&target.host))
                })
                .collect();
            candidates.sort_unstable();
            if let Some(id) = candidates
                .iter()
                .copied()
                .find(|id| self.shell_target(*id, &target.host).as_ref() == Some(target))
            {
                return Some(id);
            }
            return candidates
                .into_iter()
                .find(|id| self.plugins.attachments.claim_terminal(*id, &target.terminal));
        }
        let directory = std::path::Path::new(request.directory.as_deref()?);
        self.terminals
            .lives()
            .filter(|(id, pane)| {
                self.is_live(*id)
                    && self.terminals.host(*id).is_some_and(|host| {
                        self.hosts.iter().any(|known| known.id == host && known.is_this_machine())
                    })
                    && pane
                        .directory
                        .as_deref()
                        .is_some_and(|path| std::path::Path::new(path) == directory)
            })
            .map(|(id, _)| id)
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
            let status_panel =
                cfg!(any(target_os = "macos", windows)) && plugin.contributes_status_bar();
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
                    .any(|binding| self.bindings.same_chord(binding, chord))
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
    ) -> Vec<cordis_desktop_core::tab_menu::CommandOffer> {
        self.plugins
            .attachments
            .commands(pane)
            .into_iter()
            .map(|(plugin, offer)| cordis_desktop_core::tab_menu::CommandOffer {
                name: self
                    .plugins
                    .registry
                    .find(&plugin)
                    .map_or_else(|| plugin.clone(), |found| found.metadata().name),
                plugin,
                id: offer.id,
                title: offer.title,
            })
            .collect()
    }

    pub(crate) fn file_link(
        &self,
        pane: PaneId,
        link: &cordis_core::terminal::Link,
        cx: &gpui::App,
    ) -> Option<FileLink> {
        let path = cordis_view::links::file_path(link)?;
        let pane = self.terminals.live(pane)?;
        if path.starts_with('/') || path == "~" || path.starts_with("~/") {
            let pointed = cordis_plugin::Pointed { path, directory: None, nearby: Vec::new() };
            return Some(FileLink { pointed, at: None });
        }
        let directory = shell_directory(&pane.session);
        let nearby = link.spans.first().map_or_else(Vec::new, |span| {
            pane.session
                .directories_near(cordis_core::terminal::Position::new(span.row, span.start))
        });
        let at = link_location(pane.view.read(cx).link_location(link));
        Some(FileLink { pointed: cordis_plugin::Pointed { path, directory, nearby }, at })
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
        let otherwise = self.looked_up_directory(pane, &pointed);
        self.plugins.attachments.open_link(pane, &plugin, &action, pointed, at.as_ref(), otherwise);
    }

    /// Where the terminal is working, for a relative path its shell gave
    /// no directory for: the one lookup every plugin's surface uses too.
    fn looked_up_directory(
        &mut self,
        pane: PaneId,
        pointed: &cordis_plugin::Pointed,
    ) -> Option<BoxFuture<Option<String>>> {
        let path = &pointed.path;
        if pointed.directory.is_some() || path.starts_with('/') || path.starts_with('~') {
            return None;
        }
        let session = self.terminals.live(pane)?.session.clone();
        self.ask_shell_tty(pane, &session);
        let ttys = std::sync::Arc::clone(&self.plugins.shell_ttys);
        Some(Box::pin(terminal_directory(session, ttys, pane)))
    }
}

#[cfg(test)]
mod tests {
    use cordis_desktop_core::hosts::Host;

    use super::{link_location, machine_name};

    #[test]
    fn a_link_is_located_for_the_plugins_as_the_view_found_it() {
        let place = cordis_view::LinkPlace {
            row: 3,
            column: 9,
            fragment: "src/main.rs".into(),
            alternate_screen: true,
        };
        let location = link_location(Some(place)).unwrap();
        assert_eq!((location.row, location.column), (3, 9));
        assert_eq!(location.fragment, "src/main.rs");
        assert!(location.alternate_screen);
        assert_eq!(link_location(None), None);
    }

    #[test]
    fn a_remote_machine_is_named_by_its_ssh_target_and_a_local_one_by_this_mac() {
        let mut lab = Host { id: "lab".into(), hostname: "10.0.0.5".into(), ..Host::local() };
        lab.label = "lab-gpu".into();
        assert_eq!(machine_name(&lab, Some("studio.local")).as_deref(), Some("lab-gpu"));
        lab.label = "  ".into();
        assert_eq!(machine_name(&lab, None).as_deref(), Some("10.0.0.5"));
        let here = Host::local();
        assert_eq!(machine_name(&here, Some("studio.local")).as_deref(), Some("studio.local"));
        assert_eq!(machine_name(&here, None), None);
        // This Mac is reached over SSH to localhost, and is still this machine:
        // an agent in its terminal names it as this Mac's own tools do.
        let this_mac = Host::this_mac("lin", true);
        assert_eq!(machine_name(&this_mac, Some("studio.local")).as_deref(), Some("studio.local"));
    }
}
