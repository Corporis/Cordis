//! The host side of `cordis-plugin`: what a plugin may ask, answered here,
//! and where its panel goes.
//!
//! A plugin's [`Host`] runs its work on the session runtime and sends what
//! needs the window — a redraw, a question, the terminal brought forward —
//! back over one channel. Its [`Lease`] is the terminal's own session
//! (`Connection`). Its [`Surface`] is that session's screen: a line
//! to run waits its turn behind a key, so the two are not interleaved.
//! The inspector column draws one path for the plugin whose toggle is on:
//! the panel the host paints, or the view that plugin painted. A page the
//! attachment names covers that column — on a phone, the plugin's screen.
//! Nothing here names a plugin.
//!
//! [`Lease`]: cordis_plugin::Lease
//! [`Surface`]: cordis_plugin::Surface

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use cordis_core::TerminalSession;
use cordis_core::terminal::Input;
use cordis_desktop_core::plugins::{Attachments, Registry, Store};
use cordis_desktop_core::split::PaneId;
use cordis_desktop_core::status_bar::{Move, Side};
use cordis_desktop_core::sync::lock;
use cordis_desktop_core::web_plugins::Package;
use cordis_plugin::{Host, Plugin};
use cordis_ui::panel::PanelEvent;
use cordis_ui_gpui::{AccessoryButton, MenuView, PanelView};
use gpui::{AnyView, AppContext, Context, Entity, Subscription, Window};
use tokio::runtime::Handle;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::{oneshot, watch};

use crate::platform;
use crate::workspace::Desktop;

#[cfg(any(target_os = "macos", windows))]
pub(crate) mod edit;
mod host;
mod inspector;
mod lifecycle;
#[cfg(any(target_os = "macos", target_os = "ios", windows))]
mod pages;
mod popup;
mod requests;
mod routing;
mod shell_tty;
mod surface;

#[cfg(any(target_os = "macos", windows))]
pub(crate) use edit::{EditAction, EditUi};
pub(crate) use lifecycle::MAX_PLUGIN_STATE;
#[cfg(windows)]
pub(crate) use popup::PopupGrip;
pub(crate) use routing::{FileLink, PluginShortcut};

use host::{DesktopHost, PluginTasks};
use requests::Request;
use surface::{InputSeq, Job};

pub(crate) struct Plugins {
    pub(crate) registry: Registry,
    store: Arc<Mutex<Store>>,
    attachments: Attachments,
    sessions: HashMap<PaneId, watch::Sender<Option<Arc<TerminalSession>>>>,
    files: HashMap<PaneId, Arc<crate::files_shelf::SessionFiles>>,
    #[cfg(any(target_os = "macos", windows))]
    editors: HashMap<cordis_desktop_core::history::Target, Arc<crate::file_edit::Editor>>,
    reconnects: HashMap<PaneId, Vec<oneshot::Sender<bool>>>,
    /// The panel the host draws, when the open plugin did not paint its own.
    pub(crate) panel: Entity<PanelView>,
    /// The list a plugin's status contribution hands the host, drawn as a menu.
    #[cfg_attr(target_os = "ios", allow(dead_code))]
    pub(crate) menu: Entity<MenuView>,
    /// The plugin's own view, when the open inspector is one it painted.
    pub(crate) drawn: Option<AnyView>,
    drawn_canvas: Option<Arc<cordis_plugin_draw::Canvas>>,
    drawn_for: Option<(PaneId, String)>,
    /// The plugin the inspector is open on (`inspectorPlugin`).
    inspector: Option<String>,
    popup_anchor: Option<cordis_ui::Rect>,
    /// The popup shows the list the open plugin's status contribution
    /// handed the host, this tall unless it was dragged to a size.
    #[cfg(any(target_os = "macos", target_os = "ios", windows))]
    status_panel: Option<f32>,
    popup_sizes: HashMap<String, (f32, f32)>,
    #[cfg(not(windows))]
    popup_drag: Option<(gpui::Point<gpui::Pixels>, cordis_ui::Rect)>,
    #[cfg(windows)]
    popup_drag: Option<popup::PopupDrag>,
    /// The pages covering the inspector and running behind it.
    #[cfg(any(target_os = "macos", target_os = "ios", windows))]
    pages: pages::PageState,
    /// The attachment whose panel is on screen, told when it leaves.
    shown: Option<(PaneId, String)>,
    runtime: Handle,
    requests: UnboundedSender<Request>,
    input: Arc<InputSeq>,
    /// Remote shells' ttys, looked up when a plugin asks.
    shell_ttys: Arc<shell_tty::ShellTtys>,
    tasks: Mutex<HashMap<String, Arc<Mutex<PluginTasks>>>>,
    input_task: Option<tokio::task::JoinHandle<()>>,
    request_task: Option<gpui::Task<()>>,
    pub(crate) shutting_down: bool,
    /// The Live Activities last handed to the Apple services.
    live: Vec<cordis_desktop_core::live::Live>,
    _events: [Subscription; 2],
}

impl Drop for Plugins {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Plugins {
    /// Stops everything `id` runs: its work, its pages and their streams,
    /// then its attachments, and last what it holds plugin-wide.
    fn stop_plugin(&mut self, id: &str) {
        if let Some(tasks) = lock(&self.tasks).remove(id) {
            lock(&tasks).stop();
        }
        #[cfg(any(target_os = "macos", target_os = "ios", windows))]
        self.drop_plugin_pages(id);
        self.registry.retire(id, &mut self.attachments);
        if self.shown.as_ref().is_some_and(|(_, plugin)| plugin == id) {
            self.shown = None;
        }
        if self.drawn_for.as_ref().is_some_and(|(_, plugin)| plugin == id) {
            self.clear_drawn();
        }
    }

    pub(crate) fn shutdown(&mut self) {
        if self.shutting_down {
            return;
        }
        self.shutting_down = true;
        self.request_task.take();
        if let Some(task) = self.input_task.take() {
            task.abort();
        }
        for id in
            self.registry.plugins().iter().map(|plugin| plugin.metadata().id).collect::<Vec<_>>()
        {
            self.stop_plugin(&id);
        }
        for tasks in lock(&self.tasks).drain().map(|(_, tasks)| tasks) {
            lock(&tasks).stop();
        }
        #[cfg(any(target_os = "macos", target_os = "ios", windows))]
        self.pages.close_all();
        self.clear_drawn();
        self.sessions.clear();
        self.files.clear();
        self.reconnects.clear();
        self.inspector = None;
        self.popup_anchor = None;
        self.popup_drag = None;
        self.input.lock().queue.clear();
    }

    pub(crate) fn grant_network(&mut self, id: &str, urls: &[String]) -> std::io::Result<()> {
        lock(&self.store).grant_network(id, urls)
    }

    /// Installing, updating or reloading a package is consent to what its
    /// manifest declares — its exact addresses, and its companion's: they
    /// are allowed from then on, and any it no longer declares are not.
    /// Revoke… still withdraws them.
    pub(crate) fn allow_declared(&mut self, package: &dyn Package) -> std::io::Result<()> {
        self.grant_network(&package.metadata().id, &package.declared().addresses())
    }

    pub(crate) fn new(
        registry: Registry,
        runtime: Handle,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Self {
        let store = open_store(&registry);
        let panel = cx.new(|cx| PanelView::new(platform::symbols(), cx));
        let menu = cx.new(|cx| MenuView::new(platform::symbols(), cx));
        let events = cx.subscribe(&panel, |this, _, event: &PanelEvent, cx| {
            this.panel_event(event.clone(), cx);
        });
        let menu_events = cx.subscribe(&menu, |this, _, event: &PanelEvent, cx| {
            this.status_menu_event(event.clone(), cx);
        });
        let (requests, receiver) = tokio::sync::mpsc::unbounded_channel();
        let input = InputSeq::new();
        let input_task = spawn_input_worker(&runtime, Arc::clone(&input), requests.clone());
        let request_task = spawn_request_loop(receiver, window, cx);
        Self {
            registry,
            store: Arc::new(Mutex::new(store)),
            attachments: Attachments::default(),
            sessions: HashMap::new(),
            files: HashMap::new(),
            #[cfg(any(target_os = "macos", windows))]
            editors: HashMap::new(),
            reconnects: HashMap::new(),
            panel,
            menu,
            drawn: None,
            drawn_canvas: None,
            drawn_for: None,
            inspector: None,
            popup_anchor: None,
            #[cfg(any(target_os = "macos", target_os = "ios", windows))]
            status_panel: None,
            popup_sizes: HashMap::new(),
            popup_drag: None,
            #[cfg(any(target_os = "macos", target_os = "ios", windows))]
            pages: pages::PageState::new(),
            shown: None,
            runtime,
            requests,
            input,
            shell_ttys: Arc::default(),
            tasks: Mutex::default(),
            input_task: Some(input_task),
            request_task: Some(request_task),
            shutting_down: false,
            live: Vec::new(),
            _events: [events, menu_events],
        }
    }

    pub(crate) fn mark(&self, pane: PaneId) -> Option<cordis_plugin::Mark> {
        self.attachments.mark(pane)
    }

    pub(crate) fn input_waits(&self, pane: PaneId) -> bool {
        self.attachments.input_waits(pane)
    }

    pub(crate) fn claim_wheel(
        &mut self,
        pane: PaneId,
        wheel: cordis_plugin::Wheel,
    ) -> cordis_plugin::WheelClaim {
        self.attachments.claim_wheel(pane, wheel)
    }

    pub(crate) fn link_actions(
        &self,
        pane: PaneId,
        pointed: &cordis_plugin::Pointed,
    ) -> Vec<(String, cordis_plugin::LinkAction)> {
        self.attachments.link_actions(pane, pointed)
    }

    /// Files from this machine dropped on `pane`, whose shell is elsewhere:
    /// offered to its attachments in order until one takes them (`receive`).
    /// `false` when none did.
    pub(crate) fn offer_files(&mut self, pane: PaneId, paths: &[String]) -> bool {
        self.enabled().iter().any(|plugin| {
            let id = plugin.metadata().id;
            self.attachments
                .get_mut(pane, &id)
                .is_some_and(|attachment| attachment.receive_files(paths))
        })
    }

    /// The files session of `pane`'s shell, for the host's own use: a paste,
    /// the cache's sweep.
    pub(crate) fn file_connection(
        &self,
        pane: PaneId,
    ) -> Option<crate::files_shelf::FileConnection> {
        self.files.get(&pane).map(|shelf| shelf.connection.clone())
    }

    fn clear_drawn(&mut self) {
        self.drawn = None;
        self.drawn_canvas = None;
        self.drawn_for = None;
    }

    /// The web view is on screen, so the column under it stays empty.
    #[cfg(any(target_os = "macos", target_os = "ios", windows))]
    pub(crate) fn page_is_up(&self) -> bool {
        self.pages.web_view.is_some()
    }

    #[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
    pub(crate) fn page_is_up(&self) -> bool {
        false
    }

    /// The status popup's menu, when it holds a list the host draws rather than a page.
    #[cfg(any(target_os = "macos", target_os = "ios", windows))]
    pub(crate) fn popup_menu(&self) -> Option<Entity<MenuView>> {
        self.status_panel.is_some().then(|| self.menu.clone())
    }

    #[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
    pub(crate) fn popup_menu(&self) -> Option<Entity<MenuView>> {
        None
    }

    /// Sends now when the queue is idle and the shell is at its prompt.
    pub(crate) fn dispatch_key(
        &self,
        pane: PaneId,
        input: Input,
        waits: bool,
        send: impl FnOnce(Input),
    ) {
        if let Some(_guard) = self.input.try_fast(waits) {
            send(input);
            return;
        }
        self.input.enqueue(Job::Send { pane, input });
    }

    /// The current activation of `plugin`: its tasks, and whether it has been retired.
    fn activation(&self, plugin: &str) -> Arc<Mutex<PluginTasks>> {
        lock(&self.tasks)
            .entry(plugin.to_owned())
            .or_insert_with(|| {
                Arc::new(Mutex::new(PluginTasks {
                    stopped: self.shutting_down,
                    asking: false,
                    running: Vec::new(),
                }))
            })
            .clone()
    }

    /// The host `plugin` sees.
    pub(crate) fn host(&self, plugin: &str) -> Arc<dyn Host> {
        let tasks = self.activation(plugin);
        Arc::new(DesktopHost {
            plugin: plugin.to_owned(),
            runtime: self.runtime.clone(),
            store: Arc::clone(&self.store),
            requests: self.requests.clone(),
            tasks,
        })
    }

    pub(crate) fn is_enabled(&self, id: &str) -> bool {
        lock(&self.store).is_enabled(id)
    }

    /// Drops what an uninstalled plugin kept, without recording it as off.
    pub(crate) fn forget(&self, id: &str) -> std::io::Result<()> {
        lock(&self.store).forget(id)
    }

    fn enabled(&self) -> Vec<Arc<dyn Plugin>> {
        let plugins = self.registry.plugins().iter();
        plugins.filter(|plugin| self.is_enabled(&plugin.metadata().id)).cloned().collect()
    }

    /// The enabled plugins with a button on the status bar: id, name, and
    /// the side it takes by default — a status meter leads.
    pub(crate) fn status_buttons(&self) -> Vec<(String, String, Side)> {
        self.enabled()
            .into_iter()
            .filter(|plugin| plugin.accessory().is_some())
            .map(|plugin| {
                let metadata = plugin.metadata();
                let side =
                    if plugin.contributes_status_bar() { Side::Leading } else { Side::Trailing };
                (metadata.id, metadata.name, side)
            })
            .collect()
    }

    /// The status bar's groups, leading then trailing, as arranged.
    pub(crate) fn status_arrangement(&self) -> (Vec<String>, Vec<String>) {
        let buttons: Vec<(String, Side)> =
            self.status_buttons().into_iter().map(|(id, _, side)| (id, side)).collect();
        lock(&self.store).status_layout().arrange(&buttons)
    }

    /// Every enabled plugin still at work, as its Live Activity shows it.
    fn living(&self) -> Vec<cordis_desktop_core::live::Live> {
        // The system's blue, for a plugin whose bands carry no colour.
        use cordis_ui::ink::system::BLUE as ACCENT;
        self.enabled()
            .into_iter()
            .filter_map(|plugin| {
                let metadata = plugin.metadata();
                let status = plugin.status()?;
                cordis_desktop_core::live::living(&metadata.id, &metadata.name, &status, ACCENT)
            })
            .collect()
    }

    /// Hands the Apple services the plugins at work, and `terminals` at
    /// work, when that changed: they start, update and end the Live
    /// Activities to match. A phone's alone.
    pub(crate) fn publish_living(
        &mut self,
        terminals: Vec<cordis_desktop_core::live::Live>,
    ) -> Option<Result<(), String>> {
        let mut living = self.living();
        living.extend(terminals);
        if living == self.live {
            return None;
        }
        if !cfg!(target_os = "ios") {
            return None;
        }
        let request = serde_json::json!({"action": "liveActivities", "activities": living});
        self.live = living;
        crate::platform::apple_service(&request).map(|answer| answer.map(drop))
    }

    /// Moves `id`'s button as Settings asked, and keeps where it went.
    pub(crate) fn move_status_button(&self, id: &str, step: Move) -> std::io::Result<()> {
        let buttons: Vec<(String, Side)> =
            self.status_buttons().into_iter().map(|(id, _, side)| (id, side)).collect();
        let mut store = lock(&self.store);
        let moved = store.status_layout().moved(&buttons, id, step);
        store.set_status_layout(moved)
    }

    /// The enabled plugins with a button on the status bar, leading group
    /// first, each group as arranged.
    fn accessories(&self) -> Vec<(String, AccessoryButton)> {
        let (leading, trailing) = self.status_arrangement();
        let place = |id: &str| {
            leading
                .iter()
                .position(|button| button == id)
                .map(|at| (0, at))
                .or_else(|| trailing.iter().position(|button| button == id).map(|at| (1, at)))
        };
        let mut placed: Vec<((usize, usize), String, AccessoryButton)> = self
            .enabled()
            .into_iter()
            .filter_map(|plugin| {
                let accessory = plugin.accessory()?;
                let id = plugin.metadata().id;
                let showing = self.inspector.as_deref() == Some(id.as_str());
                let status = plugin.status();
                Some((
                    id,
                    AccessoryButton {
                        symbol: accessory.symbol,
                        name: status.as_ref().map_or(accessory.name, |status| status.label.clone()),
                        showing,
                        status_meter: plugin.contributes_status_bar(),
                        ribbon_size: status.as_ref().and_then(|status| status.ribbon_size),
                        ribbon_sweep: status.as_ref().is_some_and(|status| status.ribbon_sweep),
                        ribbon_transition: status
                            .as_ref()
                            .is_some_and(|status| status.ribbon_transition),
                        ribbon_idle_color: status
                            .as_ref()
                            .and_then(|status| status.ribbon_idle_color),
                        ribbon_pulses: status
                            .as_ref()
                            .map_or_else(Vec::new, |status| status.ribbon_pulses.clone()),
                        hidden: status.as_ref().is_some_and(|status| status.hidden),
                        segments: status.map_or_else(Vec::new, |status| status.segments),
                        leading: false,
                        shell: accessory.placement == cordis_plugin::Placement::Shell,
                    },
                ))
            })
            .filter_map(|(id, button)| {
                let at = place(&id)?;
                Some((at, id, AccessoryButton { leading: at.0 == 0, ..button }))
            })
            .collect();
        placed.sort_by_key(|(at, _, _)| *at);
        placed.into_iter().map(|(_, id, button)| (id, button)).collect()
    }
}

/// The plugins' store, with what a removed package left behind dropped.
fn open_store(registry: &Registry) -> Store {
    let mut store = cordis_desktop_core::plugins::store_path()
        .map_or_else(Store::in_memory, |path| Store::open(&path));
    // At launch, with no window to tell: what was not written stays as
    // it was on disk, and the next change writes the whole store again.
    let unwritten = |error: std::io::Error| eprintln!("cordis-desktop: plugins: {error}");
    // A package removed from the command line, or by hand, left its strings
    // and grants here. One that is on disk but did not load keeps them.
    if let Some(on_disk) = cordis_desktop_core::web_plugins::directory()
        .and_then(|dir| cordis_desktop_core::web_plugins::ids_on_disk(&dir))
    {
        store
            .retain(|id| registry.find(id).is_some() || on_disk.contains(id))
            .unwrap_or_else(unwritten);
    }
    store
}

/// Types each queued key and line in turn, until the window is gone.
fn spawn_input_worker(
    runtime: &Handle,
    input: Arc<InputSeq>,
    requests: UnboundedSender<Request>,
) -> tokio::task::JoinHandle<()> {
    runtime.spawn(async move {
        loop {
            input.wake.notified().await;
            while let Some(job) = input.next_job() {
                if !requests::drive(&requests, job).await {
                    return;
                }
            }
        }
    })
}

/// Answers each plugin request on the window, until the window is gone.
fn spawn_request_loop(
    mut receiver: UnboundedReceiver<Request>,
    window: &mut Window,
    cx: &mut Context<Desktop>,
) -> gpui::Task<()> {
    cx.spawn_in(window, async move |this, cx| {
        while let Some(request) = receiver.recv().await {
            if !requests::answer(&this, cx, request).await {
                return;
            }
        }
    })
}
