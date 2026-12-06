//! `plugins.json`: which plugins are off, the strings each one kept, the
//! addresses each package was allowed, and where the status bar's buttons sit.
//!
//! The running app is not the file's only writer: `--uninstall-plugin` and
//! `--update-plugin` change it from the command line. So every change is made
//! to what the file holds at that moment, not to the copy read at launch, and
//! a file that cannot be read is moved aside before anything is written over it.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::status_bar::Layout;

/// Where the store lives on this machine.
pub fn store_path() -> Option<PathBuf> {
    crate::storage::support_dir().map(|dir| dir.join("plugins.json"))
}

/// How many strings one plugin may keep, and their keys and values together.
/// The file is written whole on every change, so what a plugin keeps is small.
pub(super) const MAX_KEPT_KEYS: usize = 256;
pub(super) const MAX_KEPT_BYTES: usize = 1024 * 1024;
/// What the host keeps for itself: a plugin's storage keys a page cannot
/// write and that are not counted, and page methods a page cannot call.
pub const HOST_KEYS: &str = "@host.";
/// The size a plugin's popup was dragged to, `[width, height]`.
pub const POPUP_SIZE_KEY: &str = "@host.popup-size";

/// What the file holds.
#[derive(Clone, Debug, Default, PartialEq)]
struct Kept {
    disabled: BTreeSet<String>,
    storage: BTreeMap<String, BTreeMap<String, String>>,
    network: BTreeMap<String, BTreeSet<String>>,
    status_bar: Layout,
}

impl Kept {
    fn to_json(&self) -> String {
        json!({
            "disabled": self.disabled,
            "storage": self.storage,
            "network": self.network,
            "status_bar": self.status_bar,
        })
        .to_string()
    }
}

/// The file as it is on disk.
enum OnDisk {
    Missing,
    Read(Kept),
    /// There, and not all of it readable: what could be read, and why not the rest.
    Unusable(Kept, String),
}

fn read(path: &Path) -> OnDisk {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => OnDisk::Missing,
        Err(error) => OnDisk::Unusable(Kept::default(), error.to_string()),
    }
}

/// Each part that reads is kept; one that does not makes the file unusable,
/// so it is moved aside rather than written over.
fn parse(text: &str) -> OnDisk {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text) else {
        return OnDisk::Unusable(Kept::default(), "not a JSON object".into());
    };
    let mut problems = Vec::new();
    let kept = Kept {
        disabled: field(&map, "disabled", &mut problems),
        storage: field(&map, "storage", &mut problems),
        network: field(&map, "network", &mut problems),
        status_bar: field(&map, "status_bar", &mut problems),
    };
    if problems.is_empty() {
        OnDisk::Read(kept)
    } else {
        OnDisk::Unusable(kept, format!("unreadable {}", problems.join(", ")))
    }
}

fn field<T: DeserializeOwned + Default>(
    map: &Map<String, Value>,
    key: &'static str,
    problems: &mut Vec<&'static str>,
) -> T {
    match map.get(key) {
        None | Some(Value::Null) => T::default(),
        Some(value) => serde_json::from_value(value.clone()).unwrap_or_else(|_| {
            problems.push(key);
            T::default()
        }),
    }
}

/// Which plugins are off, and what each one kept.
#[derive(Debug, Default)]
pub struct Store {
    path: Option<PathBuf>,
    kept: Kept,
}

impl Store {
    /// What `path` holds; empty when it is missing. A file that cannot be
    /// read is left where it is until the first change, which moves it aside.
    pub fn open(path: &Path) -> Self {
        let kept = match read(path) {
            OnDisk::Missing => Kept::default(),
            OnDisk::Read(kept) => kept,
            OnDisk::Unusable(kept, why) => {
                eprintln!(
                    "cordis-desktop: plugins: {} is not usable ({why}); it is kept aside at the next change",
                    path.display()
                );
                kept
            }
        };
        Self { path: Some(path.to_owned()), kept }
    }

    /// Kept only for this run.
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Applies `edit` to what the file holds now and writes it when `edit`
    /// says it changed something. A file that cannot be read is moved aside
    /// first, and this store's own copy stands in for it. Nothing changes
    /// here when the write fails.
    fn change<T>(&mut self, edit: impl FnOnce(&mut Kept) -> (bool, T)) -> io::Result<T> {
        let Some(path) = self.path.clone() else { return Ok(edit(&mut self.kept).1) };
        let (mut next, unusable) = match read(&path) {
            OnDisk::Missing => (Kept::default(), None),
            OnDisk::Read(kept) => (kept, None),
            OnDisk::Unusable(_, why) => (self.kept.clone(), Some(why)),
        };
        let (changed, answer) = edit(&mut next);
        if changed {
            if let Some(why) = unusable {
                let aside = crate::storage::set_aside(&path)?;
                eprintln!(
                    "cordis-desktop: plugins: {} was not usable ({why}); kept as {}",
                    path.display(),
                    aside.display()
                );
            }
            crate::storage::write_atomically(&path, next.to_json().as_bytes())?;
        }
        self.kept = next;
        Ok(answer)
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        !self.kept.disabled.contains(id)
    }

    /// Turns a plugin on or off. A switch that could not be written is not
    /// changed.
    pub fn set_enabled(&mut self, id: &str, on: bool) -> io::Result<()> {
        self.change(|kept| {
            let changed =
                if on { kept.disabled.remove(id) } else { kept.disabled.insert(id.to_owned()) };
            (changed, ())
        })
    }

    pub fn get(&self, id: &str, key: &str) -> Option<String> {
        self.kept.storage.get(id)?.get(key).cloned()
    }

    /// Keeps `value`. `false` when the plugin already keeps all it may: a
    /// new key past the count, or a value that would take it past the size.
    /// A value that could not be written is not kept.
    pub fn set(&mut self, id: &str, key: &str, value: &str) -> io::Result<bool> {
        self.change(|kept| {
            let strings = kept.storage.entry(id.to_owned()).or_default();
            let old = strings.get(key);
            if old.map(String::as_str) == Some(value) {
                return (false, true);
            }
            if !key.starts_with(HOST_KEYS) && !fits(strings, old, key, value) {
                return (false, false);
            }
            strings.insert(key.to_owned(), value.to_owned());
            (true, true)
        })
    }

    /// Drops a plugin's switch and its strings. An uninstall, not a disable:
    /// a later install of the same id starts enabled.
    pub fn forget(&mut self, id: &str) -> io::Result<()> {
        self.change(|kept| {
            let disabled = kept.disabled.remove(id);
            let strings = kept.storage.remove(id).is_some();
            let network = kept.network.remove(id).is_some();
            (disabled || strings || network, ())
        })
    }

    /// Drops the strings and grants of every plugin `known` does not name:
    /// one removed while this host was not the one removing it.
    pub fn retain(&mut self, known: impl Fn(&str) -> bool) -> io::Result<()> {
        self.change(|kept| {
            let before = kept.storage.len() + kept.network.len();
            kept.storage.retain(|id, _| known(id));
            kept.network.retain(|id, _| known(id));
            (kept.storage.len() + kept.network.len() != before, ())
        })
    }

    pub fn network_allowed(&self, id: &str, url: &str) -> bool {
        self.is_enabled(id) && self.kept.network.get(id).is_some_and(|urls| urls.contains(url))
    }

    /// Allows exactly `urls` for `id`; empty withdraws them all.
    pub fn grant_network(&mut self, id: &str, urls: &[String]) -> io::Result<()> {
        let granted: BTreeSet<String> = urls.iter().cloned().collect();
        self.change(|kept| {
            let old = kept.network.remove(id).unwrap_or_default();
            let changed = old != granted;
            if !granted.is_empty() {
                kept.network.insert(id.to_owned(), granted);
            }
            (changed, ())
        })
    }

    pub fn status_layout(&self) -> &Layout {
        &self.kept.status_bar
    }

    /// Keeps where the status bar's buttons sit. One that could not be
    /// written is not kept.
    pub fn set_status_layout(&mut self, layout: Layout) -> io::Result<()> {
        self.change(|kept| {
            let changed = kept.status_bar != layout;
            kept.status_bar = layout;
            (changed, ())
        })
    }
}

/// Whether `strings` can take `key` = `value` (replacing `old`) within the
/// plugin's count and size. A value no longer than the one it replaces always fits.
fn fits(strings: &BTreeMap<String, String>, old: Option<&String>, key: &str, value: &str) -> bool {
    let counted = || strings.iter().filter(|(name, _)| !name.starts_with(HOST_KEYS));
    let now: usize = counted().map(|(name, value)| name.len() + value.len()).sum();
    let next = now - old.map_or(0, |old| key.len() + old.len()) + key.len() + value.len();
    !((old.is_none() && counted().count() >= MAX_KEPT_KEYS)
        || (next > now && next > MAX_KEPT_BYTES))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for one test's `plugins.json`.
    fn scratch(name: &str) -> (PathBuf, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("cordis-plugins-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plugins.json");
        (dir, path)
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
        let (dir, path) = scratch("gone");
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
        let (dir, path) = scratch("bar");
        let mut store = Store::open(&path);
        assert_eq!(store.status_layout(), &Layout::default());
        let layout = Layout {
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
    fn the_popup_size_is_one_of_the_hosts_own_keys() {
        assert!(POPUP_SIZE_KEY.starts_with(HOST_KEYS));
    }

    #[test]
    fn what_could_not_be_written_is_not_kept() {
        let (dir, _) = scratch("unwritable");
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
        let (dir, path) = scratch("kept");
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
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_json_is_moved_aside_before_the_first_change() {
        let (dir, path) = scratch("corrupt");
        let broken = r#"{"disabled":["dev.off"],"storage":{"dev.a":{"k":"v"}},}"#;
        std::fs::write(&path, broken).unwrap();
        let mut store = Store::open(&path);
        assert!(store.is_enabled("dev.off"), "nothing of a file that is not JSON is read");
        // Opening it changes nothing on disk.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        store.set_enabled("dev.b", false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("plugins.json.bak")).unwrap(), broken);
        let again = Store::open(&path);
        assert!(!again.is_enabled("dev.b"));
        // A second bad file does not replace the first one kept.
        std::fs::write(&path, "[]").unwrap();
        Store::open(&path).set_enabled("dev.c", false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("plugins.json.bak")).unwrap(), broken);
        assert_eq!(std::fs::read_to_string(dir.join("plugins.json.1.bak")).unwrap(), "[]");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_part_that_does_not_read_keeps_the_rest_and_the_file_is_kept_aside() {
        let (dir, path) = scratch("partial");
        let text = r#"{"disabled":["dev.off"],"network":{"dev.a":"not a list"},"status_bar":7}"#;
        std::fs::write(&path, text).unwrap();
        let mut store = Store::open(&path);
        assert!(!store.is_enabled("dev.off"));
        assert!(!store.network_allowed("dev.a", "not a list"));
        store.set("dev.a", "k", "v").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("plugins.json.bak")).unwrap(), text);
        let again = Store::open(&path);
        assert!(!again.is_enabled("dev.off"), "what read is written back");
        assert_eq!(again.get("dev.a", "k").as_deref(), Some("v"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_change_made_from_the_command_line_is_not_undone_by_the_app() {
        let (dir, path) = scratch("two-writers");
        let mut app = Store::open(&path);
        app.set("dev.gone", "token", "kept").unwrap();
        app.grant_network("dev.gone", &["https://example.com/events".into()]).unwrap();
        app.set_enabled("dev.gone", false).unwrap();
        // `--uninstall-plugin` while the app runs.
        Store::open(&path).forget("dev.gone").unwrap();
        app.set("dev.other", "token", "new").unwrap();
        let after = Store::open(&path);
        assert_eq!(after.get("dev.gone", "token"), None);
        assert!(after.is_enabled("dev.gone"));
        assert_eq!(after.get("dev.other", "token").as_deref(), Some("new"));
        // And the app's own copy follows what it read.
        assert_eq!(app.get("dev.gone", "token"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
