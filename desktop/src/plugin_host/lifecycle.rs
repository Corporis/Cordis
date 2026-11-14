//! Plugins meeting terminals: attaching, leaving, handing off, and being
//! turned on, off, replaced, reloaded or removed.

use std::sync::Arc;

use gpui::{AsyncWindowContext, Context, WeakEntity};
use tether_desktop::split::PaneId;
use tether_plugin::{Plugin, Tab};
use tokio::sync::{oneshot, watch};

#[cfg(target_os = "macos")]
use super::edit::EditUi;
use super::surface::{SessionSurface, lease};
use crate::workspace::Desktop;

/// The most one plugin hands to another device with a terminal (Handoff).
const MAX_HANDOFF_STATE: usize = 16 * 1024;

/// A plugin's ask to bring its terminal's session back. `false` when the window is gone.
pub(super) fn answer_reconnect(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    pane: PaneId,
    plugin: String,
    reply: oneshot::Sender<bool>,
) -> bool {
    this.update_in(cx, |this, window, cx| {
        use crate::hosting::Stage;
        if !this.plugins.is_enabled(&plugin) || !this.plugins.attachments.has(pane, &plugin) {
            let _ = reply.send(false);
        } else if this.is_live(pane) {
            let _ = reply.send(true);
        } else if matches!(this.stages.get(&pane), Some(Stage::Connecting | Stage::Asking))
            || this.reconnect_pane(pane, window, cx)
        {
            if matches!(this.stages.get(&pane), Some(Stage::Connecting | Stage::Asking)) {
                this.plugins.reconnects.entry(pane).or_default().push(reply);
            } else {
                let _ = reply.send(this.is_live(pane));
            }
        } else {
            let _ = reply.send(false);
        }
    })
    .is_ok()
}

impl Desktop {
    pub(crate) fn reload_plugin_page(&mut self, id: &str, cx: &mut Context<Self>) {
        self.plugins.stop_plugin(id);
        self.attach_plugins_everywhere();
        self.sync_plugins(cx);
        cx.notify();
    }

    fn tab(&self, pane: PaneId, plugin: &str) -> Option<Tab> {
        let session = self.plugins.sessions.get(&pane)?.subscribe();
        let lease = session.borrow().as_deref().and_then(lease);
        let host_id = self.host_of.get(&pane)?.clone();
        let host_label = self
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .map_or_else(|| host_id.clone(), |host| host.display_name());
        let surface = Arc::new(SessionSurface {
            pane,
            plugin: plugin.to_owned(),
            session: session.clone(),
            requests: self.plugins.requests.clone(),
            input: Arc::clone(&self.plugins.input),
            ttys: Arc::clone(&self.plugins.shell_ttys),
            tasks: self.plugins.activation(plugin),
        });
        Some(Tab {
            host_id,
            host_label,
            lease,
            host: self.plugins.host(plugin),
            surface,
            files: self
                .plugins
                .files
                .get(&pane)
                .map(|shelf| shelf.clone() as Arc<dyn tether_plugin::FileShelf>),
        })
    }

    /// A terminal's session arrived: each enabled plugin attaches, or, on a
    /// terminal that already has them, hears that the session changed.
    pub(crate) fn attach_plugins(&mut self, pane: PaneId) {
        // Those already on it first: the new ones are given the session as they attach.
        let session = self.panes.get(&pane).map(|pane| pane.session.clone());
        let lease = session.as_deref().and_then(lease);
        let binding = self.plugins.sessions.entry(pane).or_insert_with(|| watch::channel(None).0);
        binding.send_replace(session);
        let connection = self.plugins.files.get(&pane).map_or_else(
            || crate::files_shelf::FileConnection::new(binding.subscribe()),
            |shelf| shelf.connection.clone(),
        );
        #[cfg(target_os = "macos")]
        let editor = self.file_editor(pane, &connection);
        self.plugins.files.entry(pane).or_insert_with(|| {
            Arc::new(crate::files_shelf::SessionFiles {
                connection,
                #[cfg(target_os = "macos")]
                editor,
            })
        });
        self.plugins.attachments.connection_changed(pane, lease);
        for plugin in self.plugins.enabled() {
            let id = plugin.metadata().id;
            if !self.plugins.attachments.has(pane, &id)
                && let Some(tab) = self.tab(pane, &id)
            {
                let attachment = plugin.attach(tab);
                self.plugins.attachments.insert(pane, &id, attachment);
            }
        }
        if let Some(states) = self.handoff_plugins.remove(&pane) {
            for (plugin, state) in states {
                if let Some(attachment) = self.plugins.attachments.get_mut(pane, &plugin) {
                    attachment.accept_handoff(&state);
                }
            }
        }
    }

    /// The editor for the file target `pane` is on, shared by every terminal on it.
    #[cfg(target_os = "macos")]
    fn file_editor(
        &mut self,
        pane: PaneId,
        connection: &crate::files_shelf::FileConnection,
    ) -> Option<Arc<crate::file_edit::Editor>> {
        self.edit_target(pane).cloned().and_then(|target| {
            let label = self.hosts.iter().find(|host| host.id == target.host)?.display_name();
            let ui = EditUi(self.plugins.requests.clone());
            let editor = match self.plugins.editors.entry(target) {
                std::collections::hash_map::Entry::Occupied(slot) => slot.get().clone(),
                std::collections::hash_map::Entry::Vacant(slot) => {
                    let editor = crate::file_edit::Editor::new(
                        slot.key(),
                        label,
                        ui,
                        self.plugins.runtime.clone(),
                    )?;
                    slot.insert(editor.clone());
                    editor
                }
            };
            editor.bind(pane, connection.clone());
            Some(editor)
        })
    }

    pub(crate) fn disconnect_plugins(&mut self, pane: PaneId) {
        if let Some(session) = self.plugins.sessions.get(&pane) {
            session.send_replace(None);
        }
        if let Some(files) = self.plugins.files.get(&pane) {
            files.connection.disconnected();
        }
        self.plugins.attachments.connection_changed(pane, None);
    }

    /// Each plugin's state for this terminal, for Handoff. A state larger
    /// than `MAX_HANDOFF_STATE` is left out rather than cut.
    pub(crate) fn plugin_handoff(&self, pane: PaneId) -> Vec<serde_json::Value> {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;
        self.plugins
            .enabled()
            .iter()
            .filter_map(|plugin| {
                let id = plugin.metadata().id;
                let state = self.plugins.attachments.get(pane, &id)?.handoff_state()?;
                (state.len() <= MAX_HANDOFF_STATE)
                    .then(|| serde_json::json!({ "pluginID": id, "state": STANDARD.encode(state) }))
            })
            .collect()
    }

    pub(crate) fn detach_plugins(&mut self, pane: PaneId) {
        self.disconnect_plugins(pane);
        self.plugins.sessions.remove(&pane);
        self.plugins.shell_ttys.forget(pane);
        self.plugins.files.remove(&pane);
        if self.plugins.shown.as_ref().is_some_and(|(shown, _)| *shown == pane) {
            self.plugins.shown = None;
        }
        if self.plugins.drawn_for.as_ref().is_some_and(|(shown, _)| *shown == pane) {
            self.plugins.clear_drawn();
        }
        self.plugins.attachments.close_pane(pane);
    }

    /// Settings ▸ Extensions: off closes it on every terminal; on attaches
    /// it to every open one.
    pub(crate) fn set_plugin_enabled(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        let switched = tether_desktop::sync::lock(&self.plugins.store).set_enabled(id, on);
        if let Err(error) = switched {
            let title = if on { "Could Not Turn On" } else { "Could Not Turn Off" };
            self.settings_notice(title, &error.to_string(), cx);
            self.sync_plugins(cx);
            return;
        }
        if on {
            self.attach_plugins_everywhere();
        } else {
            self.plugins.stop_plugin(id);
            if self.plugins.inspector.as_deref() == Some(id) {
                self.close_inspector(cx);
            }
        }
        self.sync_plugins(cx);
        cx.notify();
    }

    /// Removes an installed web package: the directory, the registration,
    /// its attachments and its storage. A built-in plugin has no directory.
    pub(crate) fn uninstall_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(error) = tether_desktop::web_plugins::remove_installed(id) {
            self.report_package_error("Could Not Uninstall", error, cx);
            return;
        }
        self.plugins.stop_plugin(id);
        self.plugins.registry.unregister(id);
        if let Err(error) = self.plugins.forget(id) {
            // The package is gone; only what it kept was not dropped.
            self.report_package_error("Could Not Uninstall", &error.to_string(), cx);
        }
        if self.plugins.inspector.as_deref() == Some(id) {
            self.close_inspector(cx);
        }
        self.sync_plugins(cx);
        cx.notify();
    }

    /// Rebinds an updated web package without changing its switch, strings or grants.
    pub(crate) fn replace_plugin(
        &mut self,
        plugin: Arc<dyn Plugin>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let id = plugin.metadata().id;
        self.plugins.stop_plugin(&id);
        self.plugins.registry.replace(plugin)?;
        self.attach_plugins_everywhere();
        self.sync_plugins(cx);
        cx.notify();
        Ok(())
    }
}
