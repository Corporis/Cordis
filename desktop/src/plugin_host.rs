//! The host side of `tether-plugin`: what a plugin may ask, answered here,
//! and where its panel goes.
//!
//! A plugin's [`Host`] runs its work on the session runtime and sends what
//! needs the window — a redraw, a web address — back over one channel. Its
//! [`Lease`] is the terminal's own session (`RemoteConnection`). The
//! inspector column draws the panel of the plugin whose toggle is on, for
//! the terminal on screen. Nothing here names a plugin.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{AppContext, Context, Entity, Subscription};
use tether_desktop::plugins::{Attachments, Registry, Store};
use tether_desktop::split::PaneId;
use tether_ffi::{CancellationToken, RemoteConnection};
use tether_plugin::{BoxFuture, Forwarded, Host, Lease, Output, Plugin, Tab};
use tether_ui::panel::PanelEvent;
use tether_ui::{AccessoryButton, PanelView};
use tokio::runtime::Handle;
use tokio::sync::mpsc::UnboundedSender;

use crate::platform;
use crate::workspace::{Desktop, dark_ink};

/// What a plugin's work asks of the window.
enum Request {
    Refresh,
    Open(String),
}

/// One plugin's view of the host: its own storage, the shared runtime.
struct DesktopHost {
    plugin: String,
    runtime: Handle,
    store: Arc<Mutex<Store>>,
    requests: UnboundedSender<Request>,
}

impl DesktopHost {
    fn store(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Host for DesktopHost {
    fn spawn(&self, task: BoxFuture<()>) {
        self.runtime.spawn(task);
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<()> {
        Box::pin(tokio::time::sleep(duration))
    }

    fn refresh(&self) {
        let _ = self.requests.send(Request::Refresh);
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        let scheme = url.split_once("://").map(|(scheme, _)| scheme.to_ascii_lowercase());
        if !matches!(scheme.as_deref(), Some("http" | "https")) {
            return Err(format!("{} may open only web addresses", self.plugin));
        }
        self.requests.send(Request::Open(url.to_owned())).map_err(|_| "the window is gone".into())
    }

    fn get(&self, key: &str) -> Option<String> {
        self.store().get(&self.plugin, key)
    }

    fn set(&self, key: &str, value: &str) {
        self.store().set(&self.plugin, key, value);
    }
}

/// A terminal's session, as a plugin may use it.
struct SessionLease(Arc<RemoteConnection>);

impl Lease for SessionLease {
    fn id(&self) -> u64 {
        self.0.lease_id()
    }

    fn execute(&self, command: String) -> BoxFuture<Result<Output, String>> {
        let connection = Arc::clone(&self.0);
        Box::pin(async move {
            let output = connection
                .execute(command, CancellationToken::new())
                .await
                .map_err(|error| error.to_string())?;
            Ok(Output { status: output.status, stdout: output.stdout, stderr: output.stderr })
        })
    }

    fn forward(&self, port: u16) -> BoxFuture<Result<Forwarded, String>> {
        let connection = Arc::clone(&self.0);
        Box::pin(async move {
            let forwarded =
                connection.forward_port(port).await.map_err(|error| error.to_string())?;
            Ok(Forwarded {
                local_port: forwarded.local_port,
                already_local: forwarded.already_local,
            })
        })
    }

    fn stop(&self, port: u16) {
        self.0.stop_forward(port);
    }
}

pub(crate) struct Plugins {
    pub(crate) registry: Registry,
    store: Arc<Mutex<Store>>,
    attachments: Attachments,
    /// What the inspector column draws.
    pub(crate) panel: Entity<PanelView>,
    /// The plugin the inspector is open on (`inspectorPlugin`).
    inspector: Option<String>,
    /// The attachment whose panel is on screen, told when it leaves.
    shown: Option<(PaneId, String)>,
    runtime: Handle,
    requests: UnboundedSender<Request>,
    _events: Subscription,
}

impl Plugins {
    pub(crate) fn new(registry: Registry, runtime: Handle, cx: &mut Context<Desktop>) -> Self {
        let store = tether_desktop::plugins::store_path()
            .map_or_else(Store::in_memory, |path| Store::open(&path));
        let panel = cx.new(|_| PanelView::new(dark_ink(), platform::symbols()));
        let events = cx.subscribe(&panel, |this, _, event: &PanelEvent, cx| {
            this.panel_event(event.clone(), cx);
        });
        let (requests, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        cx.spawn(async move |this, cx| {
            while let Some(first) = receiver.recv().await {
                let mut opens = Vec::new();
                let mut next = Some(first);
                // However many arrived since the last frame, one redraw.
                while let Some(request) = next {
                    if let Request::Open(url) = request {
                        opens.push(url);
                    }
                    next = receiver.try_recv().ok();
                }
                let updated = this.update(cx, |this, cx| {
                    for url in &opens {
                        cx.open_url(url);
                    }
                    this.sync_plugins(cx);
                });
                if updated.is_err() {
                    return;
                }
            }
        })
        .detach();
        Self {
            registry,
            store: Arc::new(Mutex::new(store)),
            attachments: Attachments::default(),
            panel,
            inspector: None,
            shown: None,
            runtime,
            requests,
            _events: events,
        }
    }

    /// The host `plugin` sees.
    pub(crate) fn host(&self, plugin: &str) -> Arc<dyn Host> {
        Arc::new(DesktopHost {
            plugin: plugin.to_owned(),
            runtime: self.runtime.clone(),
            store: Arc::clone(&self.store),
            requests: self.requests.clone(),
        })
    }

    pub(crate) fn is_enabled(&self, id: &str) -> bool {
        self.store.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).is_enabled(id)
    }

    fn enabled(&self) -> Vec<Arc<dyn Plugin>> {
        let plugins = self.registry.plugins().iter();
        plugins.filter(|plugin| self.is_enabled(&plugin.metadata().id)).cloned().collect()
    }

    /// The enabled plugins with a toggle on the status bar, in order.
    fn accessories(&self) -> Vec<(String, AccessoryButton)> {
        self.enabled()
            .into_iter()
            .filter_map(|plugin| {
                let accessory = plugin.accessory()?;
                let id = plugin.metadata().id;
                let showing = self.inspector.as_deref() == Some(id.as_str());
                Some((
                    id,
                    AccessoryButton { symbol: accessory.symbol, name: accessory.name, showing },
                ))
            })
            .collect()
    }
}

impl Desktop {
    fn tab(&self, pane: PaneId, plugin: &str) -> Option<Tab> {
        let session = &self.panes.get(&pane)?.session;
        let host_id = self.host_of.get(&pane)?.clone();
        let host_label = self
            .hosts
            .iter()
            .find(|host| host.id == host_id)
            .map_or_else(|| host_id.clone(), |host| host.display_name());
        Some(Tab { host_id, host_label, lease: lease(session), host: self.plugins.host(plugin) })
    }

    /// A terminal's session arrived: each enabled plugin attaches, or, on a
    /// terminal that already has them, hears that the session changed.
    pub(crate) fn attach_plugins(&mut self, pane: PaneId) {
        // Those already on it first: the new ones are given the session as they attach.
        let lease = self.panes.get(&pane).and_then(|pane| lease(&pane.session));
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
    }

    pub(crate) fn detach_plugins(&mut self, pane: PaneId) {
        if self.plugins.shown.as_ref().is_some_and(|(shown, _)| *shown == pane) {
            self.plugins.shown = None;
        }
        self.plugins.attachments.close_pane(pane);
    }

    /// A toggle on the status bar (`TabSet.toggleInspector`): the inspector
    /// on that plugin, or closed if it already is. Zen is left, since asking
    /// for the inspector is asking to leave it.
    pub(crate) fn toggle_inspector(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((id, _)) = self.plugins.accessories().into_iter().nth(index) else { return };
        if self.shown().is_none() {
            return;
        }
        let open = self.chrome.read(cx).workspace.inspector;
        let showing = open && self.plugins.inspector.as_deref() == Some(id.as_str());
        self.plugins.inspector = (!showing).then_some(id);
        self.chrome.update(cx, |view, cx| {
            view.workspace.inspector = !showing;
            if !showing {
                view.workspace.zen = false;
            }
            cx.notify();
        });
        self.sync_plugins(cx);
        cx.notify();
    }

    /// The inspector's panel and the status bar's toggles, from where things stand.
    pub(crate) fn sync_plugins(&mut self, cx: &mut Context<Self>) {
        let open = {
            let workspace = &self.chrome.read(cx).workspace;
            workspace.inspector && !workspace.zen
        };
        let wanted = match (&self.plugins.inspector, self.shown()) {
            (Some(plugin), Some(pane)) if open => Some((pane, plugin.clone())),
            _ => None,
        };
        if wanted != self.plugins.shown {
            if let Some((pane, plugin)) = self.plugins.shown.take()
                && let Some(attachment) = self.plugins.attachments.get_mut(pane, &plugin)
            {
                attachment.shown(false);
            }
            if let Some((pane, plugin)) = &wanted
                && let Some(attachment) = self.plugins.attachments.get_mut(*pane, plugin)
            {
                attachment.shown(true);
            }
            self.plugins.shown = wanted.clone();
        }
        let panel = wanted
            .and_then(|(pane, plugin)| self.plugins.attachments.get_mut(pane, &plugin))
            .map(|attachment| attachment.inspector())
            .unwrap_or_default();
        self.plugins.panel.update(cx, |view, cx| view.show(panel, cx));
        let buttons: Vec<AccessoryButton> =
            self.plugins.accessories().into_iter().map(|(_, button)| button).collect();
        self.chrome.update(cx, |view, cx| {
            if view.accessories != buttons {
                view.accessories = buttons;
                cx.notify();
            }
        });
    }

    fn panel_event(&mut self, event: PanelEvent, cx: &mut Context<Self>) {
        if let Some((pane, plugin)) = self.plugins.shown.clone()
            && let Some(attachment) = self.plugins.attachments.get_mut(pane, &plugin)
        {
            attachment.event(event);
        }
        self.sync_plugins(cx);
    }

    /// Settings ▸ Extensions: off closes it on every terminal; on attaches
    /// it to every open one.
    pub(crate) fn set_plugin_enabled(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        self.plugins
            .store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .set_enabled(id, on);
        if on {
            let panes: Vec<PaneId> = self.panes.keys().copied().collect();
            for pane in panes {
                self.attach_plugins(pane);
            }
        } else {
            if self.plugins.shown.as_ref().is_some_and(|(_, plugin)| plugin == id) {
                self.plugins.shown = None;
            }
            self.plugins.attachments.close_plugin(id);
            if self.plugins.inspector.as_deref() == Some(id) {
                self.plugins.inspector = None;
                self.chrome.update(cx, |view, cx| {
                    view.workspace.inspector = false;
                    cx.notify();
                });
            }
        }
        self.sync_plugins(cx);
        cx.notify();
    }
}

fn lease(session: &tether_ffi::Session) -> Option<Arc<dyn Lease>> {
    session.connection().map(|connection| Arc::new(SessionLease(connection)) as Arc<dyn Lease>)
}
