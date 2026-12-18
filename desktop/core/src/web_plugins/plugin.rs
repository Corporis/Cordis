//! A web package as a [`Plugin`] and a [`Package`]. Attachment pages start
//! when shown; status contributions also provide an independent background
//! page and, when the manifest requests it, a shared status panel.
//! Installation runs no page.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cordis_plugin::{
    Accessory, Attachment, Command, Metadata, Offer, Panel, PanelEvent, Plugin, Row, SettingsEvent,
    Status, Tab, TabIndicator, TerminalTarget,
};

use super::contract::{AttachedPage, Declared, Package};
use super::gateway::{Bridge, Indicators};
use super::manifest::{Kind, Manifest};
use crate::sync::lock;

/// What one activation's pages publish. `deactivate` starts another, so a
/// call still in flight from a retired page lands in a set nobody reads.
#[derive(Clone, Default)]
struct Published {
    status: Arc<Mutex<Option<Status>>>,
    indicators: Indicators,
    /// The background page's calls: its list, and where its presses go.
    background: Arc<Mutex<std::sync::Weak<Bridge>>>,
    #[cfg(any(target_os = "macos", windows))]
    shared: Arc<Mutex<super::gateway::StatusPanelState>>,
}

pub(crate) struct WebPlugin {
    manifest: Manifest,
    root: PathBuf,
    /// The published copy `root` was when this was read.
    copy: Option<super::package::InstalledCopy>,
    published: Mutex<Published>,
    #[cfg(any(target_os = "macos", windows))]
    status_page: Mutex<Option<super::WebPage>>,
}

impl WebPlugin {
    pub(crate) fn open(manifest: Manifest, root: PathBuf) -> Self {
        Self {
            manifest,
            copy: super::package::installed_copy(&root),
            root,
            published: Mutex::default(),
            #[cfg(any(target_os = "macos", windows))]
            status_page: Mutex::default(),
        }
    }

    fn published(&self) -> Published {
        lock(&self.published).clone()
    }

    /// The running background page's calls, while it runs.
    fn background(&self) -> Option<Arc<Bridge>> {
        lock(&self.published().background).upgrade()
    }

    /// A page's calls, publishing into the current activation.
    fn bridge(&self, host: Arc<dyn cordis_plugin::Host>, tab: Option<&Tab>) -> Arc<Bridge> {
        let published = self.published();
        Bridge::open(&self.manifest, host, tab, published.status, published.indicators)
    }
}

impl Plugin for WebPlugin {
    fn metadata(&self) -> Metadata {
        Metadata {
            id: self.manifest.id.clone(),
            name: self.manifest.name.clone(),
            symbol: self.manifest.symbol.clone(),
            summary: self.manifest.summary.clone(),
        }
    }

    fn accessory(&self) -> Option<Accessory> {
        self.manifest
            .contributions
            .iter()
            .any(|item| matches!(item.kind, Kind::Panel | Kind::Command | Kind::StatusBar))
            .then(|| Accessory {
                symbol: self.manifest.symbol.clone(),
                name: self.manifest.name.clone(),
                placement: cordis_plugin::Placement::Inspector,
            })
    }

    fn attach(&self, tab: Tab) -> Box<dyn Attachment> {
        self.attach_page(tab).0
    }

    fn contributes_status_bar(&self) -> bool {
        self.manifest.contributions.iter().any(|item| item.kind == Kind::StatusBar)
    }

    fn status(&self) -> Option<Status> {
        lock(&self.published().status).clone()
    }

    fn tab_indicator(&self, target: &TerminalTarget) -> Option<TabIndicator> {
        lock(&self.published().indicators).values().find_map(|marks| marks.get(target)).cloned()
    }

    fn status_panel(&self) -> Option<Panel> {
        #[cfg(any(test, target_os = "macos", windows))]
        if self.manifest.standalone_status_panel {
            return None;
        }
        self.background()?.published_panel()
    }

    fn status_panel_event(&self, event: PanelEvent) {
        let PanelEvent::Press(id) = event else { return };
        let Some(bridge) = self.background() else { return };
        bridge.interacted();
        #[cfg(any(target_os = "macos", windows))]
        bridge.note(serde_json::json!({"type": "panel", "id": id}));
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = (bridge, id);
    }

    fn notification_activated(&self, token: &str) {
        let Some(bridge) = self.background() else { return };
        bridge.interacted();
        #[cfg(any(target_os = "macos", windows))]
        bridge.note(serde_json::json!({"type": "notificationActivation", "token": token}));
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = (bridge, token);
    }

    fn deactivate(&self) {
        *lock(&self.published) = Published::default();
        #[cfg(any(target_os = "macos", windows))]
        lock(&self.status_page).take();
    }

    fn settings(&self, _host: &dyn cordis_plugin::Host) -> Vec<Row> {
        let mut rows = Vec::new();
        if self.manifest.settings_url.is_some() {
            rows.push(Row::Button {
                id: "settings".into(),
                title: "Open Settings".into(),
                destructive: false,
            });
        }
        // One the app ships is turned off, as a built-in is.
        if !super::is_bundled(&self.manifest.id) {
            rows.push(Row::Button {
                id: "uninstall".into(),
                title: "Uninstall".into(),
                destructive: true,
            });
        }
        rows
    }

    fn setting(&self, host: &dyn cordis_plugin::Host, event: &SettingsEvent) {
        if matches!(event, SettingsEvent::Button(id) if id == "settings")
            && let Some(url) = &self.manifest.settings_url
        {
            host.open_settings(url);
        }
    }

    fn commands(&self) -> Vec<Command> {
        self.manifest
            .contributions
            .iter()
            .filter(|item| item.kind == Kind::Command)
            .map(|item| Command { id: item.id.clone(), title: item.id.clone(), chord: None })
            .collect()
    }
}

impl Package for WebPlugin {
    /// A copy mid-update — moved aside, the new one not yet in place — is
    /// not a replacement: the next look sees which one landed.
    fn replaced_on_disk(&self) -> bool {
        super::package::installed_copy(&self.root).is_some_and(|now| Some(now) != self.copy)
    }

    fn declared(&self) -> Declared {
        Declared {
            network_urls: self.manifest.network_urls.clone(),
            network_writes: self.manifest.network_writes,
            companion: self.manifest.settings_url.clone().filter(|_| self.manifest.companion),
            devices: self.manifest.devices,
        }
    }

    fn attach_page(&self, tab: Tab) -> (Box<dyn Attachment>, Option<AttachedPage>) {
        let bridge = self.bridge(tab.host.clone(), Some(&tab));
        let attachment = WebAttachment::new(&self.manifest, &self.root, bridge);
        #[cfg(any(target_os = "macos", windows))]
        let page = Some(AttachedPage::new(
            super::WebPage {
                root: self.root.clone(),
                entry: self.root.join(&self.manifest.entrypoint),
                call: attachment.bridge.clone(),
            },
            attachment.started.clone(),
        ));
        #[cfg(not(any(target_os = "macos", windows)))]
        let page = None;
        (Box::new(attachment), page)
    }

    #[cfg(any(target_os = "macos", windows))]
    fn background_page(&self, host: Arc<dyn cordis_plugin::Host>) -> Option<super::WebPage> {
        if !self
            .manifest
            .contributions
            .iter()
            .any(|item| matches!(item.kind, Kind::StatusBar | Kind::TabIndicator))
        {
            return None;
        }
        *lock(&self.published().status) = None;
        let bridge = self.bridge(host, None);
        let bridge = if self.manifest.standalone_status_panel {
            bridge.share_status_panel(self.published().shared, false)
        } else {
            bridge
        };
        *lock(&self.published().background) = Arc::downgrade(&bridge);
        Some(super::WebPage {
            root: self.root.clone(),
            entry: self.root.join(&self.manifest.entrypoint),
            call: bridge,
        })
    }

    #[cfg(any(target_os = "macos", windows))]
    fn status_page(&self, host: Arc<dyn cordis_plugin::Host>) -> Option<super::WebPage> {
        if !self.manifest.standalone_status_panel {
            return None;
        }
        let mut page = lock(&self.status_page);
        Some(
            page.get_or_insert_with(|| super::WebPage {
                root: self.root.clone(),
                entry: self.root.join(&self.manifest.entrypoint),
                call: self.bridge(host, None).share_status_panel(self.published().shared, true),
            })
            .clone(),
        )
    }
}

struct WebAttachment {
    bridge: Arc<Bridge>,
    root: PathBuf,
    entry: String,
    offers: Vec<Offer>,
    /// The inspector has been on screen: the page may run.
    started: Arc<AtomicBool>,
    /// The headless runner for hosts without a native web view.
    #[cfg(not(any(target_os = "macos", windows)))]
    page_tx: Option<std::sync::mpsc::Sender<super::page::Event>>,
}

impl WebAttachment {
    fn new(manifest: &Manifest, root: &Path, bridge: Arc<Bridge>) -> Self {
        let offers = manifest
            .contributions
            .iter()
            .filter(|item| item.kind == Kind::Command)
            .map(|item| Offer { id: item.id.clone(), title: item.id.clone() })
            .collect();
        Self {
            bridge,
            root: root.to_path_buf(),
            entry: manifest.entrypoint.clone(),
            offers,
            started: Arc::default(),
            #[cfg(not(any(target_os = "macos", windows)))]
            page_tx: None,
        }
    }

    fn shutdown(&mut self) {
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            self.page_tx.take();
        }
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn launch(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.page_tx = Some(tx);
        let root = self.root.clone();
        let entry = self.root.join(&self.entry);
        let bridge = Arc::clone(&self.bridge);
        let spawned =
            std::thread::Builder::new().name("cordis-web-plugin".into()).spawn(move || {
                super::page::serve(&root, &entry, bridge, rx);
            });
        if spawned.is_err() {
            self.page_tx.take();
            self.bridge.fail("unavailable");
        }
    }
}

impl Drop for WebAttachment {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Attachment for WebAttachment {
    fn inspector(&self) -> Panel {
        self.bridge.panel()
    }

    fn shown(&mut self, on: bool) {
        if !on || self.started.swap(on, Ordering::SeqCst) {
            return;
        }
        let entry = self.root.join(&self.entry);
        let present = std::fs::symlink_metadata(&entry)
            .is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink());
        if !present {
            self.bridge.fail("missing");
            // The runner below must not start when the file is missing.
            #[cfg(not(any(target_os = "macos", windows)))]
            return;
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        self.launch();
    }

    fn event(&mut self, event: PanelEvent) {
        let PanelEvent::Press(id) = event else { return };
        self.bridge.interacted();
        #[cfg(any(target_os = "macos", windows))]
        self.bridge.note(serde_json::json!({"type": "panel", "id": id}));
        #[cfg(not(any(target_os = "macos", windows)))]
        if let Some(tx) = &self.page_tx {
            let _ = tx.send(super::page::Event::Press(id));
        }
    }

    fn close(&mut self) {
        self.shutdown();
    }

    fn connection_changed(&mut self, lease: Option<Arc<dyn cordis_plugin::Lease>>) {
        self.bridge.set_connected(lease.is_some());
    }

    fn commands(&self) -> Vec<Offer> {
        self.offers.clone()
    }

    fn command(&mut self, id: &str) {
        #[cfg(any(target_os = "macos", windows))]
        {
            if !self.offers.iter().any(|offer| offer.id == id) {
                return;
            }
            self.bridge.interacted();
            self.bridge.note(serde_json::json!({"type": "command", "id": id}));
            self.bridge.reveal();
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        if let Some(tx) = &self.page_tx {
            self.bridge.interacted();
            let _ = tx.send(super::page::Event::Command(id.to_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use cordis_plugin::Tab;
    use cordis_plugin::testing::{Blank, FakeHost};

    use super::*;
    use crate::web_plugins::package::{install, sample_manifest, scratch, write_package};

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn deactivation_discards_cached_pages_and_shared_snapshots() {
        let root = scratch();
        let source = root.join("src");
        let mut manifest: serde_json::Value = serde_json::from_str(&sample_manifest("")).unwrap();
        manifest["standaloneStatusPanel"] = true.into();
        manifest["contributions"] = serde_json::json!([
            {"kind":"statusBar", "id":"status/jobs"},
            {"kind":"panel", "id":"panel/jobs"}
        ]);
        write_package(&source, &manifest.to_string(), "<p>jobs</p>");
        let plugin = install(&source, &root.join("plugins")).unwrap();
        let host = Arc::new(FakeHost::default());
        let background = plugin.background_page(host.clone()).unwrap();
        let panel = plugin.status_page(host.clone()).unwrap();
        background.call.call("host.panelState", r#"{"frame":{"revision":7}}"#);
        assert!(panel.call.call("host.panelState", "null").contains("\"revision\":7"));
        plugin.deactivate();
        let fresh = plugin.status_page(host).unwrap();
        assert!(!Arc::ptr_eq(&panel.call, &fresh.call));
        assert!(!fresh.call.call("host.panelState", "null").contains("\"revision\":7"));
        assert!(plugin.status().is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn a_status_contribution_hands_the_host_a_list_and_hears_its_presses() {
        let root = scratch();
        let source = root.join("src");
        let mut manifest: serde_json::Value = serde_json::from_str(&sample_manifest("")).unwrap();
        manifest["contributions"] = serde_json::json!([{"kind":"statusBar", "id":"status/jobs"}]);
        write_package(&source, &manifest.to_string(), "<p>jobs</p>");
        let plugin = install(&source, &root.join("plugins")).unwrap();
        assert!(plugin.status_panel().is_none());
        let background = plugin.background_page(Arc::new(FakeHost::default())).unwrap();
        assert!(plugin.status_panel().is_none(), "nothing listed before the page sends it");

        let list = r#"{"rows":[[{"type":"dot","color":1},{"type":"text","text":"job","press":"open:1"}]]}"#;
        assert!(background.call.call("panel.set", list).contains("\"ok\":true"));
        assert_eq!(plugin.status_panel().unwrap().rows.len(), 1);

        let focus = r#"{"directory":"/tmp"}"#;
        assert!(background.call.call("host.focus", focus).contains("permissionDenied"));
        plugin.status_panel_event(PanelEvent::Press("open:1".into()));
        assert!(background.call.take_events().iter().any(|event| event.contains("open:1")));
        assert!(!background.call.call("host.focus", focus).contains("permissionDenied"));
        assert!(!background.call.call("host.dismissPanel", "{}").contains("permissionDenied"));

        plugin.deactivate();
        assert!(plugin.status_panel().is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_retired_page_cannot_publish_into_the_next_activation() {
        let mut manifest: serde_json::Value = serde_json::from_str(&sample_manifest("")).unwrap();
        manifest["contributions"] = serde_json::json!([
            {"kind":"statusBar", "id":"status/jobs"},
            {"kind":"tabIndicator", "id":"tabs/jobs"}
        ]);
        let manifest = crate::web_plugins::manifest::parse(&manifest.to_string()).unwrap();
        let plugin = WebPlugin::open(manifest, PathBuf::from("/nonexistent"));
        let host = Arc::new(FakeHost::default());
        let retired = plugin.bridge(host.clone(), None);
        let status = r#"{"label":"Late","segments":[{"color":42,"weight":1}]}"#;
        let marks = r#"[{"target":{"host":"test.local","terminal":"/dev/ttys001"},"color":42,"label":"Late"}]"#;
        let target = TerminalTarget::new("test.local", "/dev/ttys001");
        assert!(retired.call("host.status", status).contains("true"));
        assert!(retired.call("host.tabIndicators", marks).contains("true"));
        assert!(plugin.status().is_some() && plugin.tab_indicator(&target).is_some());
        plugin.deactivate();
        // Its worker thread was already inside the call when the plugin stopped.
        assert!(retired.call("host.status", status).contains("true"));
        assert!(retired.call("host.tabIndicators", marks).contains("true"));
        assert!(plugin.status().is_none());
        assert!(plugin.tab_indicator(&target).is_none());
        let fresh = plugin.bridge(host, None);
        assert!(fresh.call("host.status", status).contains("true"));
        assert_eq!(plugin.status().unwrap().label, "Late");
    }

    #[test]
    fn the_page_is_idle_until_the_inspector_is_shown() {
        let root = scratch();
        let source = root.join("src");
        let html =
            r#"<script>cordis.call("panel.set", {rows:[[{type:"text", text:"ran"}]]});</script>"#;
        write_package(&source, &sample_manifest(""), html);
        let plugin = install(&source, &root.join("plugins")).unwrap();
        let host = Arc::new(FakeHost::default());
        let tab = Tab {
            host_id: "host.1".into(),
            host_label: "Build".into(),
            lease: None,
            host: host.clone(),
            surface: Blank::shared(),
            files: None,
        };
        let (mut attachment, page) = plugin.attach_page(tab);
        assert!(attachment.inspector().rows.is_empty());
        attachment.shown(false);
        assert!(attachment.inspector().rows.is_empty());
        let row = &plugin.settings(&*host)[0];
        assert!(matches!(row, Row::Button { destructive: true, .. }));
        assert!(page.and_then(|page| page.page()).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The app names the page and does not start the headless runner.
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn the_gui_names_the_page_once_the_inspector_is_shown() {
        let root = scratch();
        let source = root.join("src");
        write_package(&source, &sample_manifest(""), "<p>jobs</p>");
        let plugin = install(&source, &root.join("plugins")).unwrap();
        let host = Arc::new(FakeHost::default());
        let tab = Tab {
            host_id: "host.1".into(),
            host_label: "Build".into(),
            lease: None,
            host: host.clone(),
            surface: Blank::shared(),
            files: None,
        };
        let (mut attachment, page) = plugin.attach_page(tab);
        let page = page.expect("a page for the gui");
        assert!(page.page().is_none(), "no page before the inspector is shown");
        attachment.shown(true);
        let page = page.page().expect("page");
        assert!(page.entry.ends_with("web/index.html"));
        assert!(page.entry.starts_with(&page.root));
        let reply = page.call.call("host.context", "null");
        assert!(reply.contains("\"hostID\":\"host.1\""));
        assert!(attachment.inspector().rows.is_empty());
        attachment.command("command/refresh");
        let events = page.call.take_events();
        assert_eq!(events.len(), 1);
        assert!(events[0].contains("command/refresh"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
