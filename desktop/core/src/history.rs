//! Workspace metadata and retention. The SDK owns the terminal rows.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::hosts::{Host, LOCAL_ID};
use crate::library::Library;
use crate::split::{Direction, PaneId, Split};

const CLOSED_LIMIT: usize = 20;
const VERSION: u8 = 1;
pub const DEFAULT_LINES: u64 = 10_000;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Target {
    pub host: String,
    scope: String,
    profile: String,
}

impl Target {
    pub fn of(host: &Host, library: Option<&Library>) -> Option<Self> {
        if host.is_local() {
            return Some(Self::local());
        }
        let library = library?;
        let profile = library.record(&host.id)?.get("profile")?;
        Self::remote(&host.id, library.scope(), profile)
    }

    fn local() -> Self {
        Self { host: LOCAL_ID.into(), scope: String::new(), profile: String::new() }
    }

    fn remote(host: &str, scope: &str, profile: &Value) -> Option<Self> {
        let mut profile = profile.as_object()?.clone();
        for field in ["label", "tags", "modified"] {
            profile.remove(field);
        }
        let mut profile = Value::Object(profile);
        profile.sort_all_objects();
        Some(Self {
            host: host.to_owned(),
            scope: scope.to_owned(),
            profile: format!("{:x}", Sha256::digest(profile.to_string().as_bytes())),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Archive {
    pub id: Uuid,
    #[serde(default)]
    pub legacy: bool,
}

impl Archive {
    pub fn new() -> Self {
        Self { id: Uuid::new_v4(), legacy: false }
    }
}

impl Default for Archive {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Terminal {
    pub archive: Option<Archive>,
    pub pinned: Option<String>,
    pub directory: Option<String>,
    /// Each plugin's state for the terminal, as Handoff carries it
    /// (`{"pluginID", "state"}`): kept with a closed tab, so Restore Tab
    /// gives it back. Checked where it is used.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub target: Target,
    pub name: String,
    pub index: usize,
    pub terminals: Vec<Terminal>,
    pub focused: usize,
    pub layout: Option<Layout>,
}

impl Tab {
    pub fn handoff(&self, names: &[String]) -> Value {
        use serde_json::json;
        let ids: Vec<_> = self.terminals.iter().map(|_| Uuid::new_v4()).collect();
        let terminals: Vec<_> = self
            .terminals
            .iter()
            .zip(&ids)
            .enumerate()
            .map(|(index, (terminal, id))| {
                json!({"id":id,"name":names.get(index).map(String::as_str).unwrap_or("Terminal"),
                "pinnedName":terminal.pinned,"directory":terminal.directory,"index":index,
                "attachments":terminal.attachments})
            })
            .collect();
        json!({"hostID":self.target.host,"name":self.name,"focused":ids[self.focused],
            "layout":self.layout.as_ref().and_then(|layout| layout.handoff(&ids)), "terminals":terminals})
    }

    pub fn from_handoff(page: &Value, target: Target, index: usize) -> Option<Self> {
        let members = page["terminals"].as_array()?.as_slice();
        if members.is_empty() || members.len() > 64 {
            return None;
        }
        let mut ids = Vec::with_capacity(members.len());
        for member in members {
            let id = Uuid::parse_str(member["id"].as_str()?).ok()?;
            if ids.contains(&id) {
                return None;
            }
            ids.push(id);
        }
        let index_of = |id: &Value| {
            let id = Uuid::parse_str(id.as_str()?).ok()?;
            ids.iter().position(|member| *member == id)
        };
        Some(Self {
            target,
            index,
            name: page["name"].as_str()?.chars().take(256).collect(),
            terminals: members
                .iter()
                .map(|member| Terminal {
                    archive: None,
                    pinned: member["pinnedName"]
                        .as_str()
                        .map(|text| text.chars().take(256).collect()),
                    directory: member["directory"]
                        .as_str()
                        .filter(|text| text.len() <= 4096)
                        .map(str::to_owned),
                    attachments: attachments(&member["attachments"]),
                })
                .collect(),
            focused: index_of(&page["focused"]).unwrap_or(0),
            layout: legacy_layout(&page["layout"], &index_of),
        })
    }
}

/// The most plugin states one terminal carries.
const MAX_ATTACHMENTS: usize = 32;

/// A handed-over terminal's plugin states: objects only, and only so many.
fn attachments(value: &Value) -> Vec<Value> {
    let items = value.as_array().map(Vec::as_slice).unwrap_or_default();
    items.iter().filter(|item| item.is_object()).take(MAX_ATTACHMENTS).cloned().collect()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Layout {
    Terminal(usize),
    Split(Direction, Box<Layout>, Box<Layout>, f32),
}

impl Layout {
    fn handoff(&self, ids: &[Uuid]) -> Option<Value> {
        use serde_json::json;
        Some(match self {
            Self::Terminal(index) => json!({"tab":{"_0":ids.get(*index)?}}),
            Self::Split(direction, a, b, fraction) => json!({
                "split":{"_0":direction,"_1":a.handoff(ids)?,"_2":b.handoff(ids)?,"_3":fraction}
            }),
        })
    }
    pub fn capture(split: &Split, terminals: &[PaneId]) -> Option<Self> {
        Some(match split {
            Split::Pane(id) => Self::Terminal(terminals.iter().position(|member| member == id)?),
            Split::Branch { direction, first, second, fraction } => Self::Split(
                *direction,
                Box::new(Self::capture(first, terminals)?),
                Box::new(Self::capture(second, terminals)?),
                *fraction,
            ),
        })
    }

    pub fn restore(&self, terminals: &[PaneId]) -> Option<Split> {
        let mut seen = HashSet::new();
        self.restore_unique(terminals, &mut seen)
    }

    fn restore_unique(&self, terminals: &[PaneId], seen: &mut HashSet<usize>) -> Option<Split> {
        Some(match self {
            Self::Terminal(index) if seen.insert(*index) => Split::Pane(*terminals.get(*index)?),
            Self::Terminal(_) => return None,
            Self::Split(direction, first, second, fraction) => Split::Branch {
                direction: *direction,
                first: Box::new(first.restore_unique(terminals, seen)?),
                second: Box::new(second.restore_unique(terminals, seen)?),
                fraction: fraction.clamp(0.0, 1.0),
            },
        })
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Manifest {
    version: u8,
    closed: Vec<Tab>,
    open: Vec<Tab>,
}

impl Manifest {
    fn archives(&self) -> HashSet<Archive> {
        self.closed
            .iter()
            .chain(&self.open)
            .flat_map(|tab| tab.terminals.iter().filter_map(|terminal| terminal.archive))
            .collect()
    }
}

pub struct Store {
    dir: PathBuf,
    saved: Option<Manifest>,
    closed: Vec<Tab>,
    _lock: fs::File,
}

impl Store {
    /// GPUI writes its own index. A first launch can read SwiftUI's index,
    /// and use the same SDK databases without deleting any SwiftUI archive.
    pub fn open(root: &Path) -> io::Result<Self> {
        let dir = root.join("GPUI");
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        let lock =
            OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("lock"))?;
        lock.try_lock().map_err(io::Error::from)?;
        let index = dir.join("tabs.json");
        let saved = read(&index)?.map(|text| {
            serde_json::from_str::<Manifest>(&text)
                .ok()
                .filter(|manifest| manifest.version == VERSION)
        });
        // An index this build cannot read is kept under another name, and
        // history starts empty instead of staying off until someone removes it.
        let unreadable = saved == Some(None);
        if unreadable {
            fs::rename(&index, dir.join(format!("tabs-unreadable-{}.json", Uuid::new_v4())))?;
        }
        let saved = saved.flatten();
        let mut closed = match &saved {
            Some(manifest) => manifest.closed.iter().chain(&manifest.open).cloned().collect(),
            None if unreadable => Vec::new(),
            None => read(&root.join("tabs.json"))?
                .map(|text| legacy(&text))
                .transpose()?
                .unwrap_or_default(),
        };
        let mut seen = HashSet::new();
        closed.reverse();
        closed.retain(|tab| {
            let ids: Vec<_> =
                tab.terminals.iter().filter_map(|terminal| terminal.archive).collect();
            let unique: HashSet<_> = ids.iter().copied().collect();
            if tab.terminals.is_empty() || unique.len() != ids.len() || !seen.is_disjoint(&unique) {
                return false;
            }
            seen.extend(unique);
            true
        });
        closed.reverse();
        trim(&mut closed);
        // No session has opened a database in this process yet. During the
        // run a cancelled login may still hold one, so prune only here.
        // The index set aside still names its databases; they stay for this run.
        let retained = saved.as_ref().map(Manifest::archives).unwrap_or_default();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            if !unreadable
                && entry.file_type()?.is_dir()
                && let Ok(id) = Uuid::parse_str(&entry.file_name().to_string_lossy())
                && !retained.contains(&Archive { id, legacy: false })
            {
                fs::remove_dir_all(entry.path())?;
            }
        }
        Ok(Self { dir, saved, closed, _lock: lock })
    }

    pub fn closed(&self) -> &[Tab] {
        &self.closed
    }

    pub fn take(&mut self, index: usize) -> Tab {
        self.closed.remove(index)
    }

    pub fn remember(&mut self, tab: Tab) {
        self.closed.push(tab);
        trim(&mut self.closed);
    }

    pub fn path(&self, archive: Archive) -> PathBuf {
        if archive.legacy {
            self.dir.parent().expect("history root").join(archive.id.to_string().to_uppercase())
        } else {
            self.dir.join(archive.id.to_string())
        }
    }

    pub fn save(&mut self, open: Vec<Tab>) -> io::Result<()> {
        let manifest = Manifest { version: VERSION, closed: self.closed.clone(), open };
        if self.saved.as_ref() == Some(&manifest) {
            return Ok(());
        }
        let bytes = serde_json::to_vec(&manifest)?;
        crate::storage::write_atomically(&self.dir.join("tabs.json"), &bytes)?;
        self.saved = Some(manifest);
        Ok(())
    }
}

fn trim(closed: &mut Vec<Tab>) {
    closed.drain(..closed.len().saturating_sub(CLOSED_LIMIT));
}

fn read(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn legacy(text: &str) -> io::Result<Vec<Tab>> {
    let value: Value = serde_json::from_str(text)?;
    if !matches!(value["version"].as_u64(), Some(1 | 2)) {
        return Err(io::Error::other("Unknown SwiftUI session history version."));
    }
    let closed = value["closed"].as_array().ok_or_else(|| io::Error::other("Invalid history"))?;
    let open = value["open"].as_array().ok_or_else(|| io::Error::other("Invalid history"))?;
    Ok(closed.iter().chain(open).filter_map(legacy_tab).collect())
}

fn legacy_tab(record: &Value) -> Option<Tab> {
    fn target(record: &Value) -> Option<Target> {
        let host = &record["host"];
        let id = host["id"].as_str()?;
        if id == LOCAL_ID {
            return Some(Target::local());
        }
        if !host["connectionProblem"].is_null() {
            return None;
        }
        Target::remote(id, host["accountScope"].as_str().unwrap_or("local"), &host["profile"])
    }
    let first = target(record)?;
    let companions = record["companions"].as_array().map(Vec::as_slice).unwrap_or_default();
    let members: Vec<_> = std::iter::once(record).chain(companions).collect();
    if members.iter().any(|member| target(member).as_ref() != Some(&first)) {
        return None;
    }
    let index_of = |id: &Value| members.iter().position(|member| &member["id"] == id);
    let terminals = members
        .iter()
        .map(|member| Terminal {
            archive: member["historyID"]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
                .map(|id| Archive { id, legacy: true }),
            pinned: member["pinnedName"]
                .as_str()
                .or_else(|| member["name"].as_str().filter(|name| !crate::labels::is_serial(name)))
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
            directory: member["directory"].as_str().map(str::to_owned),
            attachments: Vec::new(),
        })
        .collect();
    Some(Tab {
        target: first,
        name: record["workspaceName"]
            .as_str()
            .or_else(|| record["name"].as_str())
            .unwrap_or("Tab")
            .to_owned(),
        index: record["index"].as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(usize::MAX),
        terminals,
        focused: index_of(&record["focusedTerminal"]).unwrap_or(0),
        layout: legacy_layout(&record["layout"], &index_of),
    })
}

fn legacy_layout(value: &Value, index: &impl Fn(&Value) -> Option<usize>) -> Option<Layout> {
    if let Some(tab) = value.get("tab") {
        return Some(Layout::Terminal(index(tab.get("_0")?)?));
    }
    let split = value.get("split")?;
    Some(Layout::Split(
        serde_json::from_value(split["_0"].clone()).ok()?,
        Box::new(legacy_layout(&split["_1"], index)?),
        Box::new(legacy_layout(&split["_2"], index)?),
        split["_3"].as_f64()? as f32,
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn handoff_remaps_swift_layout_without_transferring_archives() {
        let terminal = Terminal {
            archive: Some(Archive::new()),
            pinned: Some("Build".into()),
            directory: None,
            attachments: Vec::new(),
        };
        let tab = Tab {
            target: Target::local(),
            name: "Workspace".into(),
            index: 1,
            terminals: vec![terminal.clone(), terminal],
            focused: 1,
            layout: Some(Layout::Split(
                Direction::Left,
                Box::new(Layout::Terminal(1)),
                Box::new(Layout::Terminal(0)),
                0.25,
            )),
        };
        let value = tab.handoff(&[]);
        let received = Tab::from_handoff(&value, tab.target.clone(), 7).unwrap();
        assert_eq!(received.layout, tab.layout);
        assert_eq!(received.focused, 1);
        assert_eq!(received.index, 7);
        assert!(received.terminals.iter().all(|terminal| terminal.archive.is_none()));
    }

    #[test]
    fn plugin_state_goes_with_a_handoff_and_an_older_index_still_reads() {
        let state = json!({"pluginID":"tmux","state":"c2Vzc2lvbg=="});
        let terminal = Terminal {
            archive: None,
            pinned: None,
            directory: None,
            attachments: vec![state.clone()],
        };
        let tab = Tab {
            target: Target::local(),
            name: "Workspace".into(),
            index: 0,
            terminals: vec![terminal],
            focused: 0,
            layout: None,
        };
        let value = tab.handoff(&[]);
        let received = Tab::from_handoff(&value, tab.target.clone(), 0).unwrap();
        assert_eq!(received.terminals[0].attachments, [state]);
        let written = serde_json::to_value(&tab).unwrap();
        assert_eq!(serde_json::from_value::<Tab>(written).unwrap(), tab);
        let older = json!({"archive":null,"pinned":null,"directory":null});
        let read: Terminal = serde_json::from_value(older).unwrap();
        assert!(read.attachments.is_empty());
    }

    #[test]
    fn swiftui_open_workspaces_recover_layout_and_keep_their_databases() {
        let root = std::env::temp_dir().join(format!("tether-history-{}", Uuid::new_v4()));
        let old = Uuid::new_v4();
        let old_path = root.join(old.to_string().to_uppercase());
        fs::create_dir_all(&old_path).unwrap();
        let terminal = |id| json!({"id":id, "host":{"id":LOCAL_ID}});
        let mut legacy = terminal("a");
        legacy["historyID"] = json!(old);
        legacy["companions"] = json!([terminal("b")]);
        legacy["workspaceName"] = json!("Build");
        legacy["focusedTerminal"] = json!("b");
        legacy["layout"] = json!({"split": {
            "_0":"down", "_1":{"tab":{"_0":"a"}}, "_2":{"tab":{"_0":"b"}}, "_3":0.3,
        }});
        fs::write(
            root.join("tabs.json"),
            json!({"version":2,"open":[legacy],"closed":[]}).to_string(),
        )
        .unwrap();
        let mut store = Store::open(&root).unwrap();
        assert!(Store::open(&root).is_err(), "only one process may write the index");
        let tab = store.take(0);
        assert_eq!(tab.name, "Build");
        assert_eq!(tab.focused, 1);
        assert_eq!(store.path(tab.terminals[0].archive.unwrap()), old_path);
        assert_eq!(
            tab.layout.as_ref().and_then(|layout| layout.restore(&[PaneId(9), PaneId(12)])),
            Some(Split::Branch {
                direction: Direction::Down,
                first: Box::new(Split::Pane(PaneId(9))),
                second: Box::new(Split::Pane(PaneId(12))),
                fraction: 0.3,
            })
        );
        store.save(vec![tab.clone()]).unwrap();
        drop(store);
        let mut store = Store::open(&root).unwrap();
        assert_eq!(store.take(0), tab);
        store.save(Vec::new()).unwrap();
        drop(store);
        assert!(Store::open(&root).unwrap().closed().is_empty());
        assert!(old_path.is_dir());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_index_that_cannot_be_read_is_set_aside_and_history_starts_empty() {
        for unreadable in ["{ not json", r#"{"version":99,"closed":[],"open":[]}"#] {
            let root = std::env::temp_dir().join(format!("tether-history-{}", Uuid::new_v4()));
            let dir = root.join("GPUI");
            let archive = dir.join(Uuid::new_v4().to_string());
            fs::create_dir_all(&archive).unwrap();
            fs::write(dir.join("tabs.json"), unreadable).unwrap();
            // The SwiftUI index is for a first launch, not for this.
            let terminal = json!({"id":"a", "host":{"id":LOCAL_ID}});
            fs::write(
                root.join("tabs.json"),
                json!({"version":2,"open":[terminal],"closed":[]}).to_string(),
            )
            .unwrap();

            let mut store = Store::open(&root).unwrap();
            assert!(store.closed().is_empty());
            assert!(archive.is_dir());
            let kept: Vec<_> = fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .filter(|entry| entry.file_name().to_string_lossy().starts_with("tabs-unreadable-"))
                .collect();
            assert_eq!(kept.len(), 1);
            assert_eq!(fs::read_to_string(kept[0].path()).unwrap(), unreadable);
            store.save(Vec::new()).unwrap();
            drop(store);
            assert!(Store::open(&root).is_ok());
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn restored_targets_match_policy_and_account_but_ignore_cosmetic_edits() {
        let original = json!({"label":"Old", "hostname":"machine", "authentication":{"confirmation":"automatic"}});
        let mut changed = original.clone();
        changed["label"] = json!("New");
        assert_eq!(Target::remote("a", "local", &original), Target::remote("a", "local", &changed));
        assert_ne!(Target::remote("a", "local", &original), Target::remote("a", "other", &changed));
        changed["authentication"]["confirmation"] = json!("confirmConnection");
        assert_ne!(Target::remote("a", "local", &original), Target::remote("a", "local", &changed));
    }
}
