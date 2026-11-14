//! The plugins this host runs, and what it keeps for them.
//!
//! Every plugin is registered here, the built-in ones included, and every
//! one reaches the window through `tether-plugin` alone. This module knows
//! no plugin by name. It keeps the registry, which ones are turned off and
//! the strings each one kept (`plugins.json`), and which terminal carries
//! which plugin's attachment.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use tether_plugin::{
    Attachment, BoxFuture, Lease, LinkAction, Mark, Offer, Panel, Plugin, Pointed, Wheel,
    WheelClaim,
};

use crate::split::PaneId;

/// Where the store lives on this machine.
pub fn store_path() -> Option<PathBuf> {
    crate::storage::support_dir().map(|dir| dir.join("plugins.json"))
}

/// How many strings one plugin may keep, and their keys and values together.
/// The file is written whole on every change, so what a plugin keeps is small.
const MAX_KEPT_KEYS: usize = 256;
const MAX_KEPT_BYTES: usize = 1024 * 1024;
/// What the host keeps for itself: a plugin's storage keys a page cannot
/// write and that are not counted, and page methods a page cannot call.
pub const HOST_KEYS: &str = "@host.";
/// The size a plugin's popup was dragged to, `[width, height]`.
pub const POPUP_SIZE_KEY: &str = "@host.popup-size";

/// Which plugins are off, and what each one kept. Written whole on change.
#[derive(Debug, Default)]
pub struct Store {
    path: Option<PathBuf>,
    disabled: BTreeSet<String>,
    kept: BTreeMap<String, BTreeMap<String, String>>,
    network: BTreeMap<String, BTreeSet<String>>,
    /// Where the buttons sit on the status bar (`status_bar`).
    layout: crate::status_bar::Layout,
}

pub(crate) type PluginPreferences = (BTreeSet<String>, BTreeMap<String, BTreeMap<String, String>>);

impl Store {
    /// What `path` holds; empty when it is missing. One that cannot be read
    /// is left on disk and not overwritten until something changes.
    pub fn open(path: &Path) -> Self {
        let mut store = Self { path: Some(path.to_owned()), ..Self::default() };
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return store,
            Err(error) => {
                eprintln!("tether-desktop: plugins: {error}");
                return store;
            }
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            eprintln!("tether-desktop: plugins: {} is not JSON", path.display());
            return store;
        };
        store.disabled = value["disabled"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect();
        for (id, kept) in value["storage"].as_object().into_iter().flatten() {
            let pairs = kept
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
                .collect();
            store.kept.insert(id.clone(), pairs);
        }
        store.network = serde_json::from_value(value["network"].clone()).unwrap_or_default();
        store.layout = serde_json::from_value(value["status_bar"].clone()).unwrap_or_default();
        store
    }

    /// Kept only for this run.
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Take over an existing SwiftUI profile once. A GPUI store already
    /// written to disk may contain newer choices, including revoked grants.
    pub fn inherit_legacy(
        &mut self,
        plugins: &[Arc<dyn Plugin>],
        read_preferences: impl FnOnce() -> PluginPreferences,
    ) -> std::io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        if !matches!(std::fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(());
        }
        let Some(parent) = path.parent() else { return Ok(()) };
        let grants = std::fs::read(parent.join("Plugins/.network-grants.json"))
            .ok()
            .and_then(|data| {
                serde_json::from_slice::<BTreeMap<String, BTreeSet<String>>>(&data).ok()
            })
            .unwrap_or_default();
        for plugin in plugins {
            let id = plugin.metadata().id;
            let Some(old) = grants.get(&id) else { continue };
            let allowed: BTreeSet<_> =
                plugin.network_urls().iter().filter(|url| old.contains(*url)).cloned().collect();
            if !allowed.is_empty() {
                self.network.insert(id, allowed);
            }
        }
        (self.disabled, self.kept) = read_preferences();
        self.write()
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        !self.disabled.contains(id)
    }

    /// Turns a plugin on or off. A switch that could not be written is not
    /// changed.
    pub fn set_enabled(&mut self, id: &str, on: bool) -> std::io::Result<()> {
        let changed =
            if on { self.disabled.remove(id) } else { self.disabled.insert(id.to_owned()) };
        if !changed {
            return Ok(());
        }
        self.write().inspect_err(|_| {
            if on {
                self.disabled.insert(id.to_owned());
            } else {
                self.disabled.remove(id);
            }
        })
    }

    pub fn get(&self, id: &str, key: &str) -> Option<String> {
        self.kept.get(id)?.get(key).cloned()
    }

    /// Keeps `value`. `false` when the plugin already keeps all it may: a
    /// new key past the count, or a value that would take it past the size.
    /// A value that could not be written is not kept.
    pub fn set(&mut self, id: &str, key: &str, value: &str) -> std::io::Result<bool> {
        let kept = self.kept.entry(id.to_owned()).or_default();
        let old = kept.get(key);
        if old.map(String::as_str) == Some(value) {
            return Ok(true);
        }
        if !key.starts_with(HOST_KEYS) {
            let counted = || kept.iter().filter(|(name, _)| !name.starts_with(HOST_KEYS));
            let now: usize = counted().map(|(name, value)| name.len() + value.len()).sum();
            let next = now - old.map_or(0, |old| key.len() + old.len()) + key.len() + value.len();
            if (old.is_none() && counted().count() >= MAX_KEPT_KEYS)
                || (next > now && next > MAX_KEPT_BYTES)
            {
                return Ok(false);
            }
        }
        let old = kept.insert(key.to_owned(), value.to_owned());
        if let Err(error) = self.write() {
            let kept = self.kept.entry(id.to_owned()).or_default();
            match old {
                Some(old) => kept.insert(key.to_owned(), old),
                None => kept.remove(key),
            };
            return Err(error);
        }
        Ok(true)
    }

    /// Drops a plugin's switch and its strings. An uninstall, not a disable:
    /// a later install of the same id starts enabled.
    pub fn forget(&mut self, id: &str) -> std::io::Result<()> {
        let disabled = self.disabled.remove(id);
        let kept = self.kept.remove(id).is_some();
        let network = self.network.remove(id).is_some();
        if disabled || kept || network { self.write() } else { Ok(()) }
    }

    /// Drops the strings and grants of every plugin `known` does not name:
    /// one removed while this host was not the one removing it.
    pub fn retain(&mut self, known: impl Fn(&str) -> bool) -> std::io::Result<()> {
        let before = self.kept.len() + self.network.len();
        self.kept.retain(|id, _| known(id));
        self.network.retain(|id, _| known(id));
        if self.kept.len() + self.network.len() != before { self.write() } else { Ok(()) }
    }

    pub fn network_allowed(&self, id: &str, url: &str) -> bool {
        self.is_enabled(id) && self.network.get(id).is_some_and(|urls| urls.contains(url))
    }

    pub fn grant_network(&mut self, id: &str, urls: &[String]) -> std::io::Result<()> {
        let old = self.network.remove(id);
        if !urls.is_empty() {
            self.network.insert(id.to_owned(), urls.iter().cloned().collect());
        }
        if let Err(error) = self.write() {
            self.network.remove(id);
            if let Some(old) = old {
                self.network.insert(id.to_owned(), old);
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn status_layout(&self) -> &crate::status_bar::Layout {
        &self.layout
    }

    /// Keeps where the status bar's buttons sit. One that could not be
    /// written is not kept.
    pub fn set_status_layout(&mut self, layout: crate::status_bar::Layout) -> std::io::Result<()> {
        let old = std::mem::replace(&mut self.layout, layout);
        let written = self.write();
        if written.is_err() {
            self.layout = old;
        }
        written
    }

    fn write(&self) -> std::io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        let value = json!({
            "disabled": self.disabled,
            "storage": self.kept,
            "network": self.network,
            "status_bar": self.layout,
        });
        crate::storage::write_atomically(path, value.to_string().as_bytes())
    }
}

/// The plugins, in the order they were registered.
#[derive(Default)]
pub struct Registry {
    plugins: Vec<Arc<dyn Plugin>>,
    /// The ids compiled into the app. Any other plugin is an installed package.
    builtin: BTreeSet<String>,
}

impl Registry {
    /// Refused when another plugin already has its id.
    pub fn register(&mut self, plugin: Arc<dyn Plugin>) -> Result<(), String> {
        let id = plugin.metadata().id;
        if id.is_empty() || self.find(&id).is_some() {
            return Err(format!("a plugin is already registered as {id:?}"));
        }
        self.plugins.push(plugin);
        Ok(())
    }

    /// Everything registered so far shipped with the app. Called once,
    /// before the packages on disk are registered.
    pub fn seal_builtins(&mut self) {
        self.builtin = self.plugins.iter().map(|plugin| plugin.metadata().id).collect();
    }

    /// `id` is registered and was installed after shipment.
    pub fn is_package(&self, id: &str) -> bool {
        !self.builtin.contains(id) && self.find(id).is_some()
    }

    pub fn plugins(&self) -> &[Arc<dyn Plugin>] {
        &self.plugins
    }

    pub fn find(&self, id: &str) -> Option<&Arc<dyn Plugin>> {
        self.plugins.iter().find(|plugin| plugin.metadata().id == id)
    }

    /// Replaces an existing registration without moving its accessories or commands.
    pub fn replace(&mut self, plugin: Arc<dyn Plugin>) -> Result<(), String> {
        let id = plugin.metadata().id;
        let existing = self
            .plugins
            .iter_mut()
            .find(|item| item.metadata().id == id)
            .ok_or_else(|| format!("no plugin is registered as {id:?}"))?;
        *existing = plugin;
        Ok(())
    }

    /// Removes `id`. `false` when it was not registered.
    pub fn unregister(&mut self, id: &str) -> bool {
        let before = self.plugins.len();
        self.plugins.retain(|plugin| plugin.metadata().id != id);
        self.plugins.len() != before
    }
}

/// What the inspector column shows for one attachment.
/// A canvas, when the plugin painted one; otherwise the panel the host draws.
pub enum Column {
    Panel(Panel),
    Drawn(Arc<dyn Any + Send + Sync>),
}

/// A plugin's attachment, by the plugin's id.
type Attached = (String, Box<dyn Attachment>);

/// Each terminal's attachments, one per enabled plugin.
#[derive(Default)]
pub struct Attachments {
    by_pane: HashMap<PaneId, Vec<Attached>>,
}

impl Attachments {
    pub fn has(&self, pane: PaneId, plugin: &str) -> bool {
        self.by_pane.get(&pane).is_some_and(|list| list.iter().any(|(id, _)| id == plugin))
    }

    pub fn insert(&mut self, pane: PaneId, plugin: &str, attachment: Box<dyn Attachment>) {
        self.by_pane.entry(pane).or_default().push((plugin.to_owned(), attachment));
    }

    pub fn get(&self, pane: PaneId, plugin: &str) -> Option<&dyn Attachment> {
        let list = self.by_pane.get(&pane)?;
        list.iter().find(|(id, _)| id == plugin).map(|(_, attachment)| attachment.as_ref())
    }

    pub fn get_mut(&mut self, pane: PaneId, plugin: &str) -> Option<&mut Box<dyn Attachment>> {
        let list = self.by_pane.get_mut(&pane)?;
        list.iter_mut().find(|(id, _)| id == plugin).map(|(_, attachment)| attachment)
    }

    /// The inspector for `plugin` on `pane`. A painter's canvas wins; otherwise its panel.
    pub fn column(&mut self, pane: PaneId, plugin: &str) -> Column {
        let Some(attachment) = self.get_mut(pane, plugin) else {
            return Column::Panel(Panel::default());
        };
        match attachment.canvas() {
            Some(canvas) => Column::Drawn(canvas),
            None => Column::Panel(attachment.inspector()),
        }
    }

    /// What the attachments on `pane` offer for a printed path, in registration order.
    pub fn link_actions(&self, pane: PaneId, pointed: &Pointed) -> Vec<(String, LinkAction)> {
        let Some(list) = self.by_pane.get(&pane) else { return Vec::new() };
        let mut offered = Vec::new();
        for (id, attachment) in list {
            for action in attachment.link_actions(pointed) {
                offered.push((id.clone(), action));
            }
        }
        offered
    }

    /// Runs the link action with the target captured by the click or menu.
    pub fn open_link(
        &mut self,
        pane: PaneId,
        plugin: &str,
        id: &str,
        pointed: Pointed,
        at: Option<&tether_plugin::LinkLocation>,
    ) {
        let directory = at.and_then(|at| {
            self.by_pane
                .get(&pane)?
                .iter()
                .find_map(|(_, attachment)| attachment.link_directory(at))
        });
        if let Some(attachment) = self.get_mut(pane, plugin) {
            attachment.open_link(id, pointed, directory);
        }
    }

    /// The first attachment that has the shell. Later ones do not cover it.
    pub fn mark(&self, pane: PaneId) -> Option<Mark> {
        self.by_pane.get(&pane)?.iter().find_map(|(_, attachment)| attachment.mark())
    }

    pub fn shown_terminals(&self, pane: PaneId) -> impl Iterator<Item = String> + '_ {
        self.by_pane
            .get(&pane)
            .into_iter()
            .flatten()
            .flat_map(|(_, attachment)| attachment.shown_terminals())
    }

    pub fn claim_terminal(&self, pane: PaneId, terminal: &str) -> bool {
        self.by_pane
            .get(&pane)
            .into_iter()
            .flatten()
            .any(|(_, attachment)| attachment.claim_terminal(terminal))
    }

    /// Commands the attachments on `pane` will run now, in registration order.
    pub fn commands(&self, pane: PaneId) -> Vec<(String, Offer)> {
        let Some(list) = self.by_pane.get(&pane) else { return Vec::new() };
        list.iter()
            .flat_map(|(id, attachment)| {
                let id = id.clone();
                attachment.commands().into_iter().map(move |offer| (id.clone(), offer))
            })
            .collect()
    }

    pub fn input_waits(&self, pane: PaneId) -> bool {
        self.by_pane
            .get(&pane)
            .is_some_and(|list| list.iter().any(|(_, attachment)| attachment.input_waits()))
    }

    /// Puts every waiting attachment back at its prompt, in order.
    pub fn restore(&mut self, pane: PaneId) -> BoxFuture<()> {
        let mut waiting = Vec::new();
        if let Some(list) = self.by_pane.get_mut(&pane) {
            for (_, attachment) in list.iter_mut() {
                if attachment.input_waits() {
                    waiting.push(attachment.restore_input());
                }
            }
        }
        Box::pin(async move {
            for future in waiting {
                future.await;
            }
        })
    }

    /// The first attachment that keeps the wheel. `Pass` leaves it with the terminal.
    pub fn claim_wheel(&mut self, pane: PaneId, wheel: Wheel) -> WheelClaim {
        for (_, attachment) in self.by_pane.get_mut(&pane).into_iter().flatten() {
            match attachment.wheel(wheel) {
                WheelClaim::Pass => {}
                claim => return claim,
            }
        }
        WheelClaim::Pass
    }

    /// The terminal's session changed: every attachment on it hears.
    pub fn connection_changed(&mut self, pane: PaneId, lease: Option<Arc<dyn Lease>>) {
        for (_, attachment) in self.by_pane.get_mut(&pane).into_iter().flatten() {
            attachment.connection_changed(lease.clone());
        }
    }

    /// The terminal closed.
    pub fn close_pane(&mut self, pane: PaneId) {
        for (_, mut attachment) in self.by_pane.remove(&pane).unwrap_or_default() {
            attachment.close();
        }
    }

    /// The plugin was turned off: off every terminal.
    pub fn close_plugin(&mut self, plugin: &str) {
        for list in self.by_pane.values_mut() {
            list.retain_mut(|(id, attachment)| {
                if id == plugin {
                    attachment.close();
                }
                id != plugin
            });
        }
    }

    pub fn panes(&self) -> Vec<PaneId> {
        self.by_pane.keys().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use tether_plugin::{Mark, Metadata, Tab};

    use super::*;

    struct Probe {
        id: &'static str,
        closed: Arc<Mutex<Vec<String>>>,
    }

    struct Attached(String, Arc<Mutex<Vec<String>>>);

    impl Attachment for Attached {
        fn close(&mut self) {
            self.1.lock().unwrap().push(self.0.clone());
        }
    }

    impl Plugin for Probe {
        fn metadata(&self) -> Metadata {
            Metadata {
                id: self.id.into(),
                name: self.id.into(),
                symbol: String::new(),
                summary: String::new(),
            }
        }

        fn attach(&self, _tab: Tab) -> Box<dyn Attachment> {
            Box::new(Attached(self.id.into(), self.closed.clone()))
        }
    }

    fn probe(id: &'static str, closed: &Arc<Mutex<Vec<String>>>) -> Arc<dyn Plugin> {
        Arc::new(Probe { id, closed: closed.clone() })
    }

    #[test]
    fn an_id_is_registered_once() {
        let closed = Arc::default();
        let mut registry = Registry::default();
        assert!(registry.register(probe("a", &closed)).is_ok());
        assert!(registry.register(probe("a", &closed)).is_err());
        assert!(registry.register(probe("", &closed)).is_err());
        assert!(registry.unregister("a"));
        assert!(!registry.unregister("a"));
        assert!(registry.plugins().is_empty());
    }

    #[test]
    fn a_plugin_registered_after_the_built_ins_is_a_package() {
        let closed = Arc::default();
        let mut registry = Registry::default();
        registry.register(probe("built.in", &closed)).unwrap();
        registry.seal_builtins();
        registry.register(probe("dev.package", &closed)).unwrap();
        assert!(!registry.is_package("built.in"));
        assert!(registry.is_package("dev.package"));
        assert!(!registry.is_package("dev.missing"));
        registry.unregister("dev.package");
        assert!(!registry.is_package("dev.package"));
    }

    #[test]
    fn a_plugin_keeps_a_bounded_number_of_strings_and_bytes() {
        let mut store = Store::in_memory();
        for index in 0..MAX_KEPT_KEYS {
            assert!(store.set("a", &format!("key-{index}"), "v").unwrap());
        }
        assert!(!store.set("a", "one-more", "v").unwrap());
        assert_eq!(store.get("a", "one-more"), None);
        // What it already keeps can change, the host's own key is not counted,
        // and another plugin has its own room.
        assert!(store.set("a", "key-0", "w").unwrap());
        assert!(store.set("a", POPUP_SIZE_KEY, "[460,240]").unwrap());
        assert!(store.set("b", "one-more", "v").unwrap());

        let half = "x".repeat(MAX_KEPT_BYTES / 2);
        assert!(store.set("c", "first", &half).unwrap());
        assert!(!store.set("c", "second", &half).unwrap());
        assert!(store.set("c", "second", "small").unwrap());
        assert!(!store.set("c", "second", &half).unwrap());
        assert_eq!(store.get("c", "second").as_deref(), Some("small"));
        assert!(store.set("c", "first", "").unwrap());
        assert!(store.set("c", "second", &half).unwrap());
    }

    #[test]
    fn strings_and_grants_of_a_plugin_that_is_gone_are_dropped() {
        let dir = std::env::temp_dir().join(format!("tether-plugins-gone-{}", std::process::id()));
        let path = dir.join("plugins.json");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = Store::open(&path);
        for id in ["dev.here", "dev.gone"] {
            store.set(id, "token", "kept").unwrap();
            store.grant_network(id, &["https://example.com/events".into()]).unwrap();
        }
        store.set_enabled("dev.gone", false).unwrap();
        store.retain(|id| id == "dev.here").unwrap();
        let mut again = Store::open(&path);
        assert_eq!(again.get("dev.here", "token").as_deref(), Some("kept"));
        assert!(again.network_allowed("dev.here", "https://example.com/events"));
        assert_eq!(again.get("dev.gone", "token"), None);
        again.set_enabled("dev.gone", true).unwrap();
        assert!(!again.network_allowed("dev.gone", "https://example.com/events"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_status_bar_layout_is_kept_with_the_switches() {
        let dir = std::env::temp_dir().join(format!("tether-plugins-bar-{}", std::process::id()));
        let path = dir.join("plugins.json");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = Store::open(&path);
        assert_eq!(store.status_layout(), &crate::status_bar::Layout::default());
        let layout = crate::status_bar::Layout {
            leading: vec!["dev.meter".into(), "dev.tmux".into()],
            trailing: vec!["dev.files".into()],
        };
        store.set_status_layout(layout.clone()).unwrap();
        store.set_enabled("dev.ports", false).unwrap();
        let again = Store::open(&path);
        assert_eq!(again.status_layout(), &layout);
        assert!(!again.is_enabled("dev.ports"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replacing_a_plugin_preserves_its_registration_order() {
        let closed = Arc::default();
        let mut registry = Registry::default();
        registry.register(probe("a", &closed)).unwrap();
        registry.register(probe("b", &closed)).unwrap();
        let updated = probe("a", &closed);
        registry.replace(updated.clone()).unwrap();
        assert!(Arc::ptr_eq(&registry.plugins()[0], &updated));
        assert_eq!(registry.plugins()[1].metadata().id, "b");
        assert!(registry.replace(probe("missing", &closed)).is_err());
        assert_eq!(registry.plugins().len(), 2);
    }

    #[test]
    fn turning_a_plugin_off_closes_it_on_every_terminal_and_only_it() {
        let closed: Arc<Mutex<Vec<String>>> = Arc::default();
        let mut attachments = Attachments::default();
        let (one, two) = (PaneId(1), PaneId(2));
        for pane in [one, two] {
            attachments.insert(pane, "a", Box::new(Attached("a".into(), closed.clone())));
            attachments.insert(pane, "b", Box::new(Attached("b".into(), closed.clone())));
        }
        attachments.close_plugin("a");
        assert_eq!(*closed.lock().unwrap(), ["a", "a"]);
        assert!(!attachments.has(one, "a") && attachments.has(one, "b"));
        attachments.close_pane(one);
        assert_eq!(*closed.lock().unwrap(), ["a", "a", "b"]);
        assert_eq!(attachments.panes(), [two]);
    }

    struct Marked(Option<Mark>);

    impl Attachment for Marked {
        fn mark(&self) -> Option<Mark> {
            self.0.clone()
        }
    }

    #[test]
    fn the_first_mark_is_the_one_the_chip_wears() {
        let mut attachments = Attachments::default();
        let pane = PaneId(1);
        attachments.insert(pane, "a", Box::new(Marked(None)));
        attachments.insert(
            pane,
            "b",
            Box::new(Marked(Some(Mark {
                symbol: "rectangle.3.offgrid".into(),
                title: "dev".into(),
            }))),
        );
        attachments.insert(
            pane,
            "c",
            Box::new(Marked(Some(Mark { symbol: "other".into(), title: "no".into() }))),
        );
        let mark = attachments.mark(pane).unwrap();
        assert_eq!(mark.title, "dev");
        assert_eq!(mark.symbol, "rectangle.3.offgrid");
    }

    struct Data;

    impl Attachment for Data {
        fn inspector(&self) -> tether_plugin::Panel {
            tether_plugin::Panel {
                toolbar: vec![tether_ui::panel::Item::button(
                    "refresh",
                    "arrow.clockwise",
                    "Refresh",
                )],
                ..tether_plugin::Panel::default()
            }
        }
    }

    struct Painted(u8);

    impl Attachment for Painted {
        fn canvas(&self) -> Option<Arc<dyn Any + Send + Sync>> {
            Some(Arc::new(self.0))
        }
    }

    #[test]
    fn a_canvas_is_the_column_and_a_panel_stays_data() {
        let mut attachments = Attachments::default();
        let pane = PaneId(1);
        attachments.insert(pane, "data", Box::new(Data));
        attachments.insert(pane, "drawn", Box::new(Painted(7)));
        match attachments.column(pane, "data") {
            Column::Panel(panel) => assert_eq!(panel.toolbar.len(), 1),
            Column::Drawn(_) => panic!("a data attachment has no canvas"),
        }
        match attachments.column(pane, "drawn") {
            Column::Drawn(any) => assert_eq!(*any.downcast::<u8>().expect("u8"), 7),
            Column::Panel(_) => panic!("a painted attachment is not a panel"),
        }
        assert!(matches!(attachments.column(pane, "missing"), Column::Panel(_)));
    }

    struct Links {
        id: &'static str,
    }

    impl Attachment for Links {
        fn link_actions(&self, pointed: &tether_plugin::Pointed) -> Vec<tether_plugin::LinkAction> {
            vec![tether_plugin::LinkAction {
                id: format!("{}-{}", self.id, pointed.path),
                title: self.id.into(),
            }]
        }
    }

    #[test]
    fn link_actions_follow_registration_order() {
        let mut attachments = Attachments::default();
        let pane = PaneId(1);
        attachments.insert(pane, "a", Box::new(Links { id: "a" }));
        attachments.insert(pane, "b", Box::new(Links { id: "b" }));
        let pointed = tether_plugin::Pointed { path: "src".into(), directory: None };
        let actions = attachments.link_actions(pane, &pointed);
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0].0, "a");
        assert_eq!(actions[0].1.id, "a-src");
        assert_eq!(actions[1].0, "b");
        assert_eq!(actions[1].1.title, "b");
    }

    #[test]
    fn the_popup_size_is_one_of_the_hosts_own_keys() {
        assert!(POPUP_SIZE_KEY.starts_with(HOST_KEYS));
    }

    #[test]
    fn what_could_not_be_written_is_not_kept() {
        let dir =
            std::env::temp_dir().join(format!("tether-plugins-unwritable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A file where the store's folder would be: nothing can be written.
        std::fs::write(dir.join("blocked"), "").unwrap();
        let mut store = Store::open(&dir.join("blocked").join("plugins.json"));
        assert!(store.set("a", "token", "v").is_err());
        assert_eq!(store.get("a", "token"), None);
        assert!(store.set_enabled("a", false).is_err());
        assert!(store.is_enabled("a"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_store_keeps_what_is_off_and_what_each_plugin_kept() {
        let dir = std::env::temp_dir().join(format!("tether-plugins-{}", std::process::id()));
        let path = dir.join("plugins.json");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = Store::open(&path);
        assert!(store.is_enabled("a"));
        store.set_enabled("a", false).unwrap();
        store.set("b", "ignore", "8080").unwrap();
        let mut again = Store::open(&path);
        assert!(!again.is_enabled("a") && again.is_enabled("b"));
        assert_eq!(again.get("b", "ignore").as_deref(), Some("8080"));
        assert_eq!(again.get("a", "ignore"), None);
        again.forget("b").unwrap();
        let forgotten = Store::open(&path);
        assert!(forgotten.get("b", "ignore").is_none());
        assert!(forgotten.is_enabled("b"));
        std::fs::write(&path, "not json").unwrap();
        assert!(Store::open(&path).is_enabled("a"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
