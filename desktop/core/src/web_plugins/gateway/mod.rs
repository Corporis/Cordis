//! The capability gateway a page calls.
//!
//! `call` is synchronous. `host.ask` waits here, so it runs on the page's
//! thread, never on the thread that draws the window. Methods this host
//! does not act on answer `unavailable`.

mod host_calls;
mod network;
mod status;
mod storage;
#[cfg(test)]
mod tests;
mod validate;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cordis_plugin::Surface;
use cordis_plugin::{Host, Status, Tab, TabIndicator, TerminalTarget};
use cordis_ui::Tone;
use cordis_ui::panel::{Item, Panel, TextStyle};
use serde_json::Value;
#[cfg(any(target_os = "macos", windows))]
use serde_json::json;

pub(super) use self::validate::terminal_target;
use self::validate::{err, ok};
use super::manifest::Kind;
use super::manifest::Manifest;
use crate::sync::lock;

const MAX_PAYLOAD: usize = 1024 * 1024;
const MAX_KEY: usize = 128;
const MAX_TITLE: usize = 256;
const MAX_BODY: usize = 1024;

/// How long after a press the host delivered a page may still act on it:
/// write the clipboard, show a file, bring a terminal or an editor forward.
const INTERACTION_WINDOW: Duration = Duration::from_secs(2);

type Marks = std::collections::HashMap<TerminalTarget, TabIndicator>;
pub(crate) type Indicators = Arc<Mutex<std::collections::BTreeMap<uuid::Uuid, Marks>>>;

#[cfg(any(target_os = "macos", windows))]
#[derive(Default)]
pub(super) struct StatusPanelState {
    snapshot: Option<Value>,
    panel: std::sync::Weak<Bridge>,
    background: std::sync::Weak<Bridge>,
    subscribed: bool,
}

/// What only a running page uses. Compiled with the script runner, and with the tests.
struct WebState {
    surface: Option<Arc<dyn Surface>>,
    host_id: String,
    host_label: String,
    connected: AtomicBool,
    storage: bool,
    status: Option<(String, Arc<Mutex<Option<Status>>>)>,
    indicators: Option<(uuid::Uuid, Indicators)>,
    has_panel: bool,
    panel_height: AtomicU32,
    /// The page's view is on screen. Only the host says so (`PAGE_SHOWN`).
    shown: AtomicBool,
    /// When the host last delivered a press to the page.
    pressed: Mutex<Option<Instant>>,
    settings_url: Option<String>,
    /// The manifest declared `companion` for `settings_url`.
    companion: bool,
    /// The manifest declared `devices.notify`. Only a Mac sends them.
    #[cfg(any(target_os = "macos", windows))]
    devices: bool,
}

impl WebState {
    fn new(
        manifest: &Manifest,
        tab: Option<&Tab>,
        status: Arc<Mutex<Option<Status>>>,
        indicators: Indicators,
    ) -> Self {
        Self {
            surface: tab.map(|tab| tab.surface.clone()),
            host_id: tab.map(|tab| tab.host_id.clone()).unwrap_or_default(),
            host_label: tab.map(|tab| tab.host_label.clone()).unwrap_or_default(),
            connected: AtomicBool::new(tab.is_some_and(|tab| tab.lease.is_some())),
            storage: manifest.storage,
            status: manifest
                .contributions
                .iter()
                .any(|item| item.kind == Kind::StatusBar)
                .then(|| (manifest.name.clone(), status)),
            indicators: manifest
                .contributions
                .iter()
                .any(|item| item.kind == Kind::TabIndicator)
                .then(|| (uuid::Uuid::new_v4(), indicators)),
            has_panel: tab.is_some()
                && manifest.contributions.iter().any(|item| item.kind == Kind::Panel),
            settings_url: manifest.settings_url.clone(),
            companion: manifest.companion,
            #[cfg(any(target_os = "macos", windows))]
            devices: manifest.devices,
            panel_height: Default::default(),
            shown: AtomicBool::new(false),
            pressed: Mutex::new(None),
        }
    }
}

pub(crate) struct Bridge {
    #[cfg(any(target_os = "macos", windows))]
    status_panel: Option<(Arc<Mutex<StatusPanelState>>, bool)>,
    host: Arc<dyn Host>,
    web: WebState,
    /// JSON values the Mac page should hear, oldest first.
    #[cfg(any(target_os = "macos", windows))]
    events: Arc<Mutex<Vec<String>>>,
    #[cfg(any(target_os = "macos", windows))]
    network: super::network::Network,
    #[cfg(any(target_os = "macos", windows))]
    network_urls: Vec<String>,
    /// The manifest declared `network.write`: POST and PUT to `network_urls`.
    #[cfg(any(target_os = "macos", windows))]
    network_writes: bool,
    /// What the page last sent with `panel.set`, or the host's word on why it failed.
    panel: Mutex<Option<Panel>>,
    /// When this page's last notices for other devices were sent, newest
    /// last: a page in a loop does not flood the person's phone.
    #[cfg(any(target_os = "macos", windows))]
    device_notices: Mutex<std::collections::VecDeque<std::time::Instant>>,
}

impl Bridge {
    pub(crate) fn open(
        manifest: &Manifest,
        host: Arc<dyn Host>,
        tab: Option<&Tab>,
        status: Arc<Mutex<Option<Status>>>,
        indicators: Indicators,
    ) -> Arc<Self> {
        Arc::new(Self {
            #[cfg(any(target_os = "macos", windows))]
            status_panel: None,
            host,
            web: WebState::new(manifest, tab, status, indicators),
            #[cfg(any(target_os = "macos", windows))]
            events: Default::default(),
            #[cfg(any(target_os = "macos", windows))]
            network: Default::default(),
            #[cfg(any(target_os = "macos", windows))]
            network_urls: manifest.network_urls.clone(),
            #[cfg(any(target_os = "macos", windows))]
            network_writes: manifest.network_writes,
            panel: Mutex::new(None),
            #[cfg(any(target_os = "macos", windows))]
            device_notices: Mutex::default(),
        })
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn share_status_panel(
        mut self: Arc<Self>,
        state: Arc<Mutex<StatusPanelState>>,
        visible: bool,
    ) -> Arc<Self> {
        let bridge = Arc::get_mut(&mut self).expect("new status page bridge");
        bridge.status_panel = Some((state.clone(), visible));
        bridge.web.has_panel = visible;
        {
            let mut state = lock(&state);
            if visible {
                state.panel = Arc::downgrade(&self);
            } else {
                state.background = Arc::downgrade(&self);
            }
        }
        self
    }

    pub(crate) fn panel(&self) -> Panel {
        self.published_panel().unwrap_or_default()
    }

    /// The panel, once the page has sent one.
    pub(crate) fn published_panel(&self) -> Option<Panel> {
        lock(&self.panel).clone()
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn reveal(&self) {
        if let Some(surface) = &self.web.surface {
            surface.focus();
            surface.show();
        }
    }

    pub(crate) fn fail(&self, message: &str) {
        let text: String = message.chars().filter(|c| !c.is_control()).take(MAX_BODY).collect();
        let panel = Panel {
            rows: vec![vec![
                Item::Symbol {
                    name: "exclamationmark.triangle".into(),
                    tone: Tone::Warning,
                    help: None,
                },
                Item::text(text, TextStyle::Body),
            ]],
            ..Panel::default()
        };
        self.replace(panel);
    }

    fn replace(&self, panel: Panel) {
        *lock(&self.panel) = Some(panel);
        self.host.refresh();
    }

    /// One event for the page. The host draws again so the page can hear it.
    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn note(&self, message: Value) {
        queue_event(&self.events, &*self.host, message, false);
    }
}

impl super::PageCall for Bridge {
    fn call(&self, method: &str, payload: &str) -> String {
        Self::call(self, method, payload)
    }

    fn panel_height(&self) -> Option<f32> {
        let height = self.web.panel_height.load(Ordering::Relaxed);
        (height != 0).then_some(height as f32)
    }

    fn wake(&self) {
        self.host.refresh();
    }

    #[cfg(any(target_os = "macos", windows))]
    fn take_events(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.events))
    }

    #[cfg(any(target_os = "macos", windows))]
    fn activate(&self, token: &str) {
        self.interacted();
        self.note(json!({"type":"notificationActivation","token":token}));
    }

    #[cfg(any(target_os = "macos", windows))]
    fn reply_queued(&self) {
        let policy = self.host.clone();
        let host = self.host.clone();
        let events = self.events.clone();
        self.network.reply_queued(
            move |url| policy.network_allowed(url),
            move |message, terminal| queue_event(&events, &*host, message, terminal),
        );
    }

    #[cfg(any(target_os = "macos", windows))]
    fn page_closed(&self) {
        self.web.shown.store(false, Ordering::SeqCst);
        self.network.close(None);
        lock(&self.events).clear();
        self.clear_indicators();
        if let Some((state, visible)) = &self.status_panel {
            let mut state = lock(state);
            if *visible {
                state.subscribed = false;
            } else {
                state.snapshot = None;
            }
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.clear_indicators();
    }
}

#[cfg(any(target_os = "macos", windows))]
fn queue_event(
    events: &Mutex<Vec<String>>,
    host: &dyn Host,
    message: Value,
    terminal: bool,
) -> bool {
    let text = super::script_safe(&message.to_string());
    let mut events = lock(events);
    if !terminal
        && (events.len() >= 63
            || events.iter().map(String::len).sum::<usize>() + text.len() > MAX_PAYLOAD)
    {
        return false;
    }
    if events.len() == 64 {
        events.pop();
    }
    events.push(text);
    drop(events);
    host.refresh();
    true
}

/// The page's calls. Compiled with the script runner, and with the tests.
impl Bridge {
    pub(crate) fn set_connected(&self, on: bool) {
        self.web.connected.store(on, Ordering::SeqCst);
    }

    /// The host is delivering a press to the page: a panel button, a command.
    pub(crate) fn interacted(&self) {
        *lock(&self.web.pressed) = Some(Instant::now());
    }

    /// A page the person is at: its panel on screen, or a press the host
    /// just delivered to it — from its own view or from the list the host
    /// draws for it. A background page nobody pressed, and a hidden panel,
    /// are not.
    fn attended(&self) -> bool {
        (self.web.has_panel && self.web.shown.load(Ordering::SeqCst))
            || lock(&self.web.pressed).is_some_and(|at| at.elapsed() <= INTERACTION_WINDOW)
    }

    /// JSON `{ok, value|error}` for one call. `payload` is a JSON text.
    pub(crate) fn call(&self, method: &str, payload: &str) -> String {
        if method.len() > MAX_KEY || payload.len() > MAX_PAYLOAD {
            return err("malformed");
        }
        match method {
            // The host's own word: `dispatch` and the runner refuse it from a page.
            super::serve::PAGE_SHOWN => {
                self.web.shown.store(payload == "true", Ordering::SeqCst);
                ok(Value::Null)
            }
            "panel.set" => self.set_panel(payload),
            "storage.plugin.get" => self.storage_get(payload),
            "storage.plugin.set" => self.storage_set(payload),
            "host.notice" => self.notice(payload),
            "host.notify" => self.notify(payload),
            #[cfg(any(target_os = "macos", windows))]
            "host.notifyDevices" => self.notify_devices(payload),
            #[cfg(any(target_os = "macos", windows))]
            "host.panelState" => self.panel_state(payload),
            #[cfg(any(target_os = "macos", windows))]
            "host.retryPanel" => self.retry_panel(),
            "host.notificationPermission" => self.notification_permission(),
            #[cfg(any(target_os = "macos", windows))]
            "host.requestNotifications" => self.request_notifications(),
            #[cfg(any(target_os = "macos", windows))]
            "host.ensureCompanion" => self.ensure_companion(),
            "host.settingsSnapshot" => self.settings_snapshot(),
            "host.copyText" => self.copy_text(payload),
            "host.revealFile" => self.reveal_file(payload),
            "host.ask" => self.ask(payload),
            super::serve::PAGE_CONTEXT | "host.context" => ok(self.context_value()),
            "host.status" => self.set_status(payload),
            "host.tabIndicators" => self.set_indicators(payload),
            "host.focus" => self.focus(payload),
            "host.panelHeight" => self.set_panel_height(payload),
            "host.dismissPanel" => self.dismiss_panel(),
            "host.openSettings" => self.open_settings(),
            "host.reconnect" => self.reconnect(),
            "network.stream" | "network.post" | "network.put" | "network.closeStream" => {
                self.network_call(method, payload)
            }
            _ => err("unknown method"),
        }
    }
}
