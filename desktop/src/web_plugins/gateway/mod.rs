//! The capability gateway a page calls.
//!
//! `call` is synchronous. `host.ask` waits here, so it runs on the page's
//! thread, never on the thread that draws the window. Methods this host
//! does not act on answer `unavailable`.

#[cfg(any(test, feature = "web"))]
mod host_calls;
#[cfg(any(test, feature = "web"))]
mod network;
#[cfg(any(test, feature = "web"))]
mod status;
#[cfg(any(test, feature = "web"))]
mod storage;
#[cfg(test)]
mod tests;
#[cfg(any(test, feature = "web"))]
mod validate;

#[cfg(any(test, feature = "web"))]
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(any(test, feature = "web"))]
use std::time::{Duration, Instant};

#[cfg(any(test, feature = "web"))]
use serde_json::Value;
#[cfg(all(feature = "gui", target_os = "macos"))]
use serde_json::json;
#[cfg(any(test, feature = "web"))]
use tether_plugin::Surface;
use tether_plugin::{Host, Status, Tab, TabIndicator, TerminalTarget};
use tether_ui::Tone;
use tether_ui::panel::{Item, Panel, TextStyle};

#[cfg(any(test, feature = "web"))]
use self::validate::{err, ok};
#[cfg(any(test, feature = "web"))]
use super::manifest::Kind;
use super::manifest::Manifest;
use crate::sync::lock;

#[cfg(any(test, feature = "web"))]
const MAX_PAYLOAD: usize = 1024 * 1024;
#[cfg(any(test, feature = "web"))]
const MAX_KEY: usize = 128;
#[cfg(any(test, feature = "web"))]
const MAX_TITLE: usize = 256;
const MAX_BODY: usize = 1024;

/// How long after a press the host delivered a page may still act on it:
/// write the clipboard, show a file, bring a terminal or an editor forward.
#[cfg(any(test, feature = "web"))]
const INTERACTION_WINDOW: Duration = Duration::from_secs(2);

type Marks = std::collections::HashMap<TerminalTarget, TabIndicator>;
pub(crate) type Indicators = Arc<Mutex<std::collections::BTreeMap<uuid::Uuid, Marks>>>;

#[cfg(all(feature = "gui", feature = "web", target_os = "macos"))]
#[derive(Default)]
pub(super) struct StatusPanelState {
    snapshot: Option<Value>,
    panel: std::sync::Weak<Bridge>,
    background: std::sync::Weak<Bridge>,
    subscribed: bool,
}

/// What only a running page uses. Compiled with the script runner, and with the tests.
#[cfg(any(test, feature = "web"))]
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
}

#[cfg(any(test, feature = "web"))]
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
            panel_height: Default::default(),
            shown: AtomicBool::new(false),
            pressed: Mutex::new(None),
        }
    }
}

pub(crate) struct Bridge {
    #[cfg(all(feature = "gui", feature = "web", target_os = "macos"))]
    status_panel: Option<(Arc<Mutex<StatusPanelState>>, bool)>,
    host: Arc<dyn Host>,
    #[cfg(any(test, feature = "web"))]
    web: WebState,
    /// JSON values the Mac page should hear, oldest first.
    #[cfg(all(feature = "gui", target_os = "macos"))]
    events: Arc<Mutex<Vec<String>>>,
    #[cfg(all(feature = "gui", target_os = "macos"))]
    network: super::network::Network,
    #[cfg(all(feature = "gui", target_os = "macos"))]
    network_urls: Vec<String>,
    panel: Mutex<Panel>,
}

impl Bridge {
    pub(crate) fn open(
        manifest: &Manifest,
        host: Arc<dyn Host>,
        tab: Option<&Tab>,
        status: Arc<Mutex<Option<Status>>>,
        indicators: Indicators,
    ) -> Arc<Self> {
        #[cfg(not(any(test, feature = "web")))]
        let _ = (manifest, tab, status, indicators);
        Arc::new(Self {
            #[cfg(all(feature = "gui", feature = "web", target_os = "macos"))]
            status_panel: None,
            host,
            #[cfg(any(test, feature = "web"))]
            web: WebState::new(manifest, tab, status, indicators),
            #[cfg(all(feature = "gui", target_os = "macos"))]
            events: Default::default(),
            #[cfg(all(feature = "gui", target_os = "macos"))]
            network: Default::default(),
            #[cfg(all(feature = "gui", target_os = "macos"))]
            network_urls: manifest.network_urls.clone(),
            panel: Mutex::new(Panel::default()),
        })
    }

    #[cfg(all(feature = "gui", feature = "web", target_os = "macos"))]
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
        lock(&self.panel).clone()
    }

    #[cfg(all(feature = "gui", target_os = "macos"))]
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
        *lock(&self.panel) = panel;
        self.host.refresh();
    }

    /// One event for the page. The host draws again so the page can hear it.
    #[cfg(all(feature = "gui", target_os = "macos"))]
    pub(crate) fn note(&self, message: Value) {
        queue_event(&self.events, &*self.host, message, false);
    }
}

#[cfg(feature = "web")]
impl tether_plugin::PageCall for Bridge {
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

    #[cfg(all(feature = "gui", target_os = "macos"))]
    fn take_events(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.events))
    }

    #[cfg(all(feature = "gui", target_os = "macos"))]
    fn activate(&self, token: &str) {
        self.interacted();
        self.note(json!({"type":"notificationActivation","token":token}));
    }

    #[cfg(all(feature = "gui", target_os = "macos"))]
    fn reply_queued(&self) {
        let policy = self.host.clone();
        let host = self.host.clone();
        let events = self.events.clone();
        self.network.reply_queued(
            move |url| policy.network_allowed(url),
            move |message, terminal| queue_event(&events, &*host, message, terminal),
        );
    }

    #[cfg(all(feature = "gui", target_os = "macos"))]
    fn page_closed(&self) {
        self.web.shown.store(false, Ordering::SeqCst);
        self.network.close(None);
        lock(&self.events).clear();
        self.clear_indicators();
        #[cfg(feature = "web")]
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

#[cfg(any(test, feature = "web"))]
impl Drop for Bridge {
    fn drop(&mut self) {
        self.clear_indicators();
    }
}

#[cfg(all(feature = "gui", target_os = "macos"))]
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
#[cfg(any(test, feature = "web"))]
impl Bridge {
    pub(crate) fn set_connected(&self, on: bool) {
        self.web.connected.store(on, Ordering::SeqCst);
    }

    /// The host is delivering a press to the page: a panel button, a command.
    pub(crate) fn interacted(&self) {
        *lock(&self.web.pressed) = Some(Instant::now());
    }

    /// A panel the person is at: on screen, or just pressed. A background
    /// page, a hidden one and a panel nobody touched are not.
    fn attended(&self) -> bool {
        self.web.has_panel
            && (self.web.shown.load(Ordering::SeqCst)
                || lock(&self.web.pressed).is_some_and(|at| at.elapsed() <= INTERACTION_WINDOW))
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
            "host.notify" => self.notify(payload),
            #[cfg(all(feature = "gui", feature = "web", target_os = "macos"))]
            "host.panelState" => self.panel_state(payload),
            #[cfg(all(feature = "gui", feature = "web", target_os = "macos"))]
            "host.retryPanel" => self.retry_panel(),
            "host.notificationPermission" => self.notification_permission(),
            #[cfg(all(feature = "gui", target_os = "macos"))]
            "host.requestNotifications" => self.request_notifications(),
            #[cfg(all(feature = "gui", target_os = "macos"))]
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
