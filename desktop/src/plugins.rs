//! The plugins this host runs, and what it keeps for them.
//!
//! Every plugin is registered here, the built-in ones included, and every
//! one reaches the window through `tether-plugin` alone. This module knows
//! no plugin by name. It keeps the registry, which ones are turned off and
//! the strings each one kept (`plugins.json`), and which terminal carries
//! which plugin's attachment.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use tether_plugin::{Attachment, Lease, Plugin};

use crate::split::PaneId;

/// Where the store lives on this machine.
pub fn store_path() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("Tether").join("plugins.json"))
}

/// Which plugins are off, and what each one kept. Written whole on change.
#[derive(Debug, Default)]
pub struct Store {
    path: Option<PathBuf>,
    disabled: BTreeSet<String>,
    kept: BTreeMap<String, BTreeMap<String, String>>,
}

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
        store
    }

    /// Kept only for this run.
    pub fn in_memory() -> Self {
        Self::default()
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        !self.disabled.contains(id)
    }

    pub fn set_enabled(&mut self, id: &str, on: bool) {
        let changed =
            if on { self.disabled.remove(id) } else { self.disabled.insert(id.to_owned()) };
        if changed {
            self.save();
        }
    }

    pub fn get(&self, id: &str, key: &str) -> Option<String> {
        self.kept.get(id)?.get(key).cloned()
    }

    pub fn set(&mut self, id: &str, key: &str, value: &str) {
        let kept = self.kept.entry(id.to_owned()).or_default();
        if kept.get(key).map(String::as_str) != Some(value) {
            kept.insert(key.to_owned(), value.to_owned());
            self.save();
        }
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let value = json!({ "disabled": self.disabled, "storage": self.kept });
        let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
            let staged = path.with_extension("json.new");
            std::fs::write(&staged, value.to_string())?;
            std::fs::rename(&staged, path)
        });
        if let Err(error) = written {
            eprintln!("tether-desktop: plugins: {error}");
        }
    }
}

/// The plugins, in the order they were registered.
#[derive(Default)]
pub struct Registry {
    plugins: Vec<Arc<dyn Plugin>>,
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

    pub fn plugins(&self) -> &[Arc<dyn Plugin>] {
        &self.plugins
    }

    pub fn find(&self, id: &str) -> Option<&Arc<dyn Plugin>> {
        self.plugins.iter().find(|plugin| plugin.metadata().id == id)
    }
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

    pub fn get_mut(&mut self, pane: PaneId, plugin: &str) -> Option<&mut Box<dyn Attachment>> {
        let list = self.by_pane.get_mut(&pane)?;
        list.iter_mut().find(|(id, _)| id == plugin).map(|(_, attachment)| attachment)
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

    use tether_plugin::{Metadata, Tab};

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
        assert_eq!(registry.plugins().len(), 1);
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

    #[test]
    fn the_store_keeps_what_is_off_and_what_each_plugin_kept() {
        let dir = std::env::temp_dir().join(format!("tether-plugins-{}", std::process::id()));
        let path = dir.join("plugins.json");
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = Store::open(&path);
        assert!(store.is_enabled("a"));
        store.set_enabled("a", false);
        store.set("b", "ignore", "8080");
        let again = Store::open(&path);
        assert!(!again.is_enabled("a") && again.is_enabled("b"));
        assert_eq!(again.get("b", "ignore").as_deref(), Some("8080"));
        assert_eq!(again.get("a", "ignore"), None);
        std::fs::write(&path, "not json").unwrap();
        assert!(Store::open(&path).is_enabled("a"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
