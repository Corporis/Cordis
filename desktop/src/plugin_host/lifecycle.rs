//! Plugins meeting terminals: attaching, leaving, handing off, and being
//! turned on, off, replaced, reloaded or removed.

use std::sync::Arc;

use cordis_desktop_core::split::PaneId;
use cordis_desktop_core::web_plugins::Package;
use cordis_plugin::Tab;
use gpui::{AsyncWindowContext, Context, WeakEntity};
use tokio::sync::{oneshot, watch};

#[cfg(any(target_os = "macos", windows))]
use super::edit::EditUi;
use super::surface::{SessionSurface, lease};
use crate::workspace::Desktop;

/// The most state one plugin keeps with a terminal in history, and the most
/// one read back may carry: the one limit for both directions.
pub(crate) const MAX_PLUGIN_STATE: usize = 16 * 1024;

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
        } else if matches!(this.terminals.stage(pane), Some(Stage::Connecting | Stage::Asking))
            || this.reconnect_pane(pane, window, cx)
        {
            if matches!(this.terminals.stage(pane), Some(Stage::Connecting | Stage::Asking)) {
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
        let host_id = self.terminals.host(pane)?.to_owned();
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
            files: self.plugins.files.get(&pane).map(|shelf| {
                #[cfg(windows)]
                if shelf.on_this_machine {
                    return Arc::new(crate::platform::LocalShelf::new(
                        shelf.connection.clone(),
                        EditUi(self.plugins.requests.clone()),
                    )) as Arc<dyn cordis_plugin::FileShelf>;
                }
                shelf.clone() as Arc<dyn cordis_plugin::FileShelf>
            }),
        })
    }

    /// A terminal's session arrived: each enabled plugin attaches, or, on a
    /// terminal that already has them, hears that the session changed.
    pub(crate) fn attach_plugins(&mut self, pane: PaneId) {
        // Those already on it first: the new ones are given the session as they attach.
        let session = self.terminals.live(pane).map(|pane| pane.session.clone());
        let lease = session.as_deref().and_then(lease);
        let binding = self.plugins.sessions.entry(pane).or_insert_with(|| watch::channel(None).0);
        binding.send_replace(session);
        let connection = self.plugins.files.get(&pane).map_or_else(
            || crate::files_shelf::FileConnection::new(binding.subscribe()),
            |shelf| shelf.connection.clone(),
        );
        #[cfg(any(target_os = "macos", windows))]
        let editor = self.file_editor(pane, &connection);
        let on_this_machine = crate::platform::REVEALS_FILES
            && self.terminals.host(pane) == Some(cordis_desktop_core::hosts::LOCAL_ID);
        self.plugins.files.entry(pane).or_insert_with(|| {
            Arc::new(crate::files_shelf::SessionFiles {
                connection,
                on_this_machine,
                in_flight: Arc::clone(&self.background.in_flight),
                #[cfg(any(target_os = "macos", windows))]
                editor,
            })
        });
        self.plugins.attachments.connection_changed(pane, lease);
        for plugin in self.plugins.enabled() {
            let id = plugin.metadata().id;
            if !self.plugins.attachments.has(pane, &id)
                && let Some(tab) = self.tab(pane, &id)
            {
                let attached = match self.plugins.registry.package(&id) {
                    Some(package) => package.attach_page(tab),
                    None => (plugin.attach(tab), None),
                };
                let registry = &self.plugins.registry;
                self.plugins.attachments.insert(pane, &id, attached, |id| registry.rank(id));
            }
        }
        let states = self
            .terminals
            .get_mut(pane)
            .map(|terminal| std::mem::take(&mut terminal.plugin_states));
        for (plugin, state) in states.unwrap_or_default() {
            if let Some(attachment) = self.plugins.attachments.get_mut(pane, &plugin) {
                attachment.restore_state(&state);
            }
        }
    }

    /// The editor for the file target `pane` is on, shared by every terminal on it.
    #[cfg(any(target_os = "macos", windows))]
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
        self.plugins.shell_ttys.forget(pane);
        self.plugins.attachments.connection_changed(pane, None);
    }

    /// Each plugin's state for this terminal, kept with it in history. A
    /// state larger than `MAX_PLUGIN_STATE` is left out rather than cut.
    pub(crate) fn plugin_states(&self, pane: PaneId) -> Vec<serde_json::Value> {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;
        self.plugins
            .enabled()
            .iter()
            .filter_map(|plugin| {
                let id = plugin.metadata().id;
                let state = self
                    .plugins
                    .attachments
                    .get(pane, &id)
                    .and_then(|attachment| attachment.saved_state());
                #[cfg(windows)]
                let state = state.or_else(|| {
                    let pending = &self.terminals.get(pane)?.plugin_states;
                    pending.iter().find(|(plugin, _)| *plugin == id).map(|(_, bytes)| bytes.clone())
                });
                let state = state?;
                (state.len() <= MAX_PLUGIN_STATE)
                    .then(|| serde_json::json!({ "pluginID": id, "state": STANDARD.encode(state) }))
            })
            .collect()
    }

    pub(crate) fn detach_plugins(&mut self, pane: PaneId) {
        self.disconnect_plugins(pane);
        self.plugins.sessions.remove(&pane);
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
        let switched = cordis_desktop_core::sync::lock(&self.plugins.store).set_enabled(id, on);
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

    /// Removes an installed web package: what it runs — pages, streams,
    /// attachments — stops first, then the directory, the registration and
    /// its storage go. A built-in plugin has no directory. One whose files
    /// would not go is attached again, as it was.
    pub(crate) fn uninstall_plugin(&mut self, id: &str, cx: &mut Context<Self>) {
        self.plugins.stop_plugin(id);
        if let Err(error) = cordis_desktop_core::web_plugins::remove_installed(id) {
            self.attach_plugins_everywhere();
            self.report_package_error("Could Not Uninstall", error, cx);
            self.sync_plugins(cx);
            return;
        }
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

    /// Packages another process published a newer copy of (`--update-plugin`,
    /// a developer's script), read again and rebound as Reload does. What
    /// will not read is said in the log; the copy running stays.
    pub(crate) fn reload_replaced_packages(&mut self, cx: &mut Context<Self>) {
        let replaced: Vec<String> = self
            .plugins
            .registry
            .packages()
            .filter(|package| package.replaced_on_disk())
            .map(|package| package.metadata().id)
            .collect();
        let Some(root) = cordis_desktop_core::web_plugins::directory() else { return };
        for id in replaced {
            let reread = cordis_desktop_core::web_plugins::reopen(&root, &id)
                .map_err(str::to_owned)
                .and_then(|package| self.replace_plugin(package, cx));
            if let Err(error) = reread {
                eprintln!("cordis-desktop: plugins: {id}: not reloaded: {error}");
            }
        }
    }

    /// Rebinds an updated web package without changing its switch or
    /// strings; its grants become what it now declares. Those are saved
    /// before anything stops, so a refusal leaves the old one running.
    pub(crate) fn replace_plugin(
        &mut self,
        package: Arc<dyn Package>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let id = package.metadata().id;
        if !self.plugins.registry.is_package(&id) {
            return Err(format!("{id} is not installed"));
        }
        self.plugins
            .allow_declared(&*package)
            .map_err(|error| format!("its network access was not saved: {error}"))?;
        self.plugins.stop_plugin(&id);
        self.plugins.registry.replace(package)?;
        self.attach_plugins_everywhere();
        self.sync_plugins(cx);
        cx.notify();
        Ok(())
    }
}
