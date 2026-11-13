//! A web package as a [`Plugin`]. Attachment pages start when shown; status
//! contributions also provide an independent background page and, when the
//! manifest requests it, a shared status panel. Installation runs no page.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tether_plugin::{
    Accessory, Attachment, Command, Metadata, Offer, Panel, PanelEvent, Plugin, Row, SettingsEvent,
    Status, Tab, TabIndicator, TerminalTarget,
};

use super::gateway::{Bridge, Indicators};
use super::manifest::{Kind, Manifest};
use crate::sync::lock;

/// What one activation's pages publish. `deactivate` starts another, so a
/// call still in flight from a retired page lands in a set nobody reads.
#[derive(Clone, Default)]
struct Published {
    status: Arc<Mutex<Option<Status>>>,
    indicators: Indicators,
    #[cfg(all(feature = "gui", feature = "web", target_os = "macos"))]
    shared: Arc<Mutex<super::gateway::StatusPanelState>>,
}

pub(crate) struct WebPlugin {
    manifest: Manifest,
    root: PathBuf,
    published: Mutex<Published>,
    #[cfg(all(feature = "gui", feature = "web", target_os = "macos"))]
    status_page: Mutex<Option<tether_plugin::WebPage>>,
}

impl WebPlugin {
    pub(crate) fn open(manifest: Manifest, root: PathBuf) -> Self {
        Self {
            manifest,
            root,
            published: Mutex::default(),
            #[cfg(all(feature = "gui", feature = "web", target_os = "macos"))]
            status_page: Mutex::default(),
        }
    }

    fn published(&self) -> Published {
        lock(&self.published).clone()
    }

    /// A page's calls, publishing into the current activation.
    fn bridge(&self, host: Arc<dyn tether_plugin::Host>, tab: Option<&Tab>) -> Arc<Bridge> {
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
            })
    }

    fn attach(&self, tab: Tab) -> Box<dyn Attachment> {
        let bridge = self.bridge(tab.host.clone(), Some(&tab));
        Box::new(WebAttachment::new(&self.manifest, &self.root, bridge))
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

    fn network_urls(&self) -> &[String] {
        &self.manifest.network_urls
    }

    fn deactivate(&self) {
        *lock(&self.published) = Published::default();
        #[cfg(all(feature = "gui", feature = "web", target_os = "macos"))]
        lock(&self.status_page).take();
    }

    #[cfg(all(feature = "gui", target_os = "macos"))]
    fn background_page(
        &self,
        host: Arc<dyn tether_plugin::Host>,
    ) -> Option<tether_plugin::WebPage> {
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
        #[cfg(feature = "web")]
        let bridge = if self.manifest.standalone_status_panel {
            bridge.share_status_panel(self.published().shared, false)
        } else {
            bridge
        };
        Some(tether_plugin::WebPage {
            root: self.root.clone(),
            entry: self.root.join(&self.manifest.entrypoint),
            call: bridge,
        })
    }

    #[cfg(all(feature = "gui", feature = "web", target_os = "macos"))]
    fn status_page(&self, host: Arc<dyn tether_plugin::Host>) -> Option<tether_plugin::WebPage> {
        if !self.manifest.standalone_status_panel {
            return None;
        }
        let mut page = lock(&self.status_page);
        Some(
            page.get_or_insert_with(|| tether_plugin::WebPage {
                root: self.root.clone(),
                entry: self.root.join(&self.manifest.entrypoint),
                call: self.bridge(host, None).share_status_panel(self.published().shared, true),
            })
            .clone(),
        )
    }

    fn settings(&self, _host: &dyn tether_plugin::Host) -> Vec<Row> {
        let mut rows = Vec::new();
        if self.manifest.settings_url.is_some() {
            rows.push(Row::Button {
                id: "settings".into(),
                title: "Open Settings".into(),
                destructive: false,
            });
        }
        rows.push(Row::Button {
            id: "uninstall".into(),
            title: "Uninstall".into(),
            destructive: true,
        });
        rows
    }

    fn setting(&self, host: &dyn tether_plugin::Host, event: &SettingsEvent) {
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

struct WebAttachment {
    bridge: Arc<Bridge>,
    root: PathBuf,
    entry: String,
    offers: Vec<Offer>,
    started: bool,
    /// The headless runner. A Mac app shows the page instead, so it has no thread.
    #[cfg(all(feature = "web", not(all(feature = "gui", target_os = "macos"))))]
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
            started: false,
            #[cfg(all(feature = "web", not(all(feature = "gui", target_os = "macos"))))]
            page_tx: None,
        }
    }

    fn shutdown(&mut self) {
        #[cfg(all(feature = "web", not(all(feature = "gui", target_os = "macos"))))]
        {
            self.page_tx.take();
        }
    }

    #[cfg(all(feature = "web", not(all(feature = "gui", target_os = "macos"))))]
    fn launch(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.page_tx = Some(tx);
        let root = self.root.clone();
        let entry = self.root.join(&self.entry);
        let bridge = Arc::clone(&self.bridge);
        let spawned =
            std::thread::Builder::new().name("tether-web-plugin".into()).spawn(move || {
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

    fn web_page(&self) -> Option<tether_plugin::WebPage> {
        #[cfg(all(feature = "gui", target_os = "macos"))]
        {
            if !self.started {
                return None;
            }
            let entry = self.root.join(&self.entry);
            let present = std::fs::symlink_metadata(&entry)
                .is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink());
            if !present {
                return None;
            }
            Some(tether_plugin::WebPage {
                root: self.root.clone(),
                entry,
                call: self.bridge.clone(),
            })
        }
        #[cfg(not(all(feature = "gui", target_os = "macos")))]
        None
    }

    fn shown(&mut self, on: bool) {
        if !on || self.started {
            return;
        }
        self.started = true;
        let entry = self.root.join(&self.entry);
        let present = std::fs::symlink_metadata(&entry)
            .is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink());
        if !present {
            self.bridge.fail("missing");
            // The runner below must not start when the file is missing.
            #[cfg(all(feature = "web", not(all(feature = "gui", target_os = "macos"))))]
            return;
        }
        #[cfg(all(feature = "web", not(all(feature = "gui", target_os = "macos"))))]
        self.launch();
    }

    fn event(&mut self, event: PanelEvent) {
        let PanelEvent::Press(id) = event else { return };
        #[cfg(any(test, feature = "web"))]
        self.bridge.interacted();
        #[cfg(all(feature = "gui", target_os = "macos"))]
        self.bridge.note(serde_json::json!({"type": "panel", "id": id}));
        #[cfg(all(feature = "web", not(all(feature = "gui", target_os = "macos"))))]
        if let Some(tx) = &self.page_tx {
            let _ = tx.send(super::page::Event::Press(id));
        }
        #[cfg(not(feature = "web"))]
        let _ = id;
    }

    fn close(&mut self) {
        self.shutdown();
    }

    fn connection_changed(&mut self, lease: Option<Arc<dyn tether_plugin::Lease>>) {
        #[cfg(any(test, feature = "web"))]
        self.bridge.set_connected(lease.is_some());
        #[cfg(not(any(test, feature = "web")))]
        let _ = lease;
    }

    fn commands(&self) -> Vec<Offer> {
        self.offers.clone()
    }

    fn command(&mut self, id: &str) {
        #[cfg(all(feature = "gui", target_os = "macos"))]
        {
            if !self.offers.iter().any(|offer| offer.id == id) {
                return;
            }
            self.bridge.interacted();
            self.bridge.note(serde_json::json!({"type": "command", "id": id}));
            self.bridge.reveal();
        }
        #[cfg(all(feature = "web", not(all(feature = "gui", target_os = "macos"))))]
        if let Some(tx) = &self.page_tx {
            self.bridge.interacted();
            let _ = tx.send(super::page::Event::Command(id.to_owned()));
        }
        #[cfg(not(feature = "web"))]
        let _ = id;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tether_plugin::Tab;
    use tether_plugin::testing::{Blank, FakeHost};

    use super::*;
    use crate::web_plugins::package::{install, sample_manifest, scratch, write_package};

    #[cfg(all(feature = "gui", feature = "web", target_os = "macos"))]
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
            r#"<script>tether.call("panel.set", {rows:[[{type:"text", text:"ran"}]]});</script>"#;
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
        let mut attachment = plugin.attach(tab);
        assert!(attachment.inspector().rows.is_empty());
        attachment.shown(false);
        assert!(attachment.inspector().rows.is_empty());
        let row = &plugin.settings(&*host)[0];
        assert!(matches!(row, Row::Button { destructive: true, .. }));
        assert!(attachment.web_page().is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The app names the page and does not start the headless runner.
    #[cfg(all(feature = "gui", target_os = "macos"))]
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
        let mut attachment = plugin.attach(tab);
        attachment.shown(true);
        let page = attachment.web_page().expect("page");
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
