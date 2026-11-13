//! Adapts the desktop's tab lifecycle to the SDK's history writer.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gpui::{Context, Window};
use tether_desktop::history::{Archive, Layout, Store, Tab, Target, Terminal};
use tether_desktop::hosts::Host;
use tether_desktop::split::PaneId;
use tether_desktop::workspaces::{Workspace, WorkspaceId};
use tether_ffi::SessionHistory;

use super::Desktop;

pub(crate) struct History {
    store: Option<Store>,
    pub(super) panes: HashMap<PaneId, Record>,
    problem: Arc<Mutex<Option<String>>>,
    pub(crate) lines: Option<u64>,
}

pub(super) struct Record {
    target: Target,
    terminal: Terminal,
    restored: bool,
}

#[derive(Clone)]
pub(crate) struct Launch {
    pub(crate) directory: Option<String>,
    archive: Option<(PathBuf, bool)>,
    lines: Option<u64>,
    problem: Arc<Mutex<Option<String>>>,
}

impl Launch {
    pub(crate) fn archive(self) -> Option<Arc<SessionHistory>> {
        let (path, legacy) = self.archive?;
        let reopening = legacy || path.join("history.sqlite").is_file();
        match SessionHistory::open(path.to_string_lossy().into_owned(), self.lines, reopening) {
            Ok(archive) => Some(archive),
            Err(error) => {
                *self.problem.lock().unwrap() = Some(error.to_string());
                None
            }
        }
    }
}

impl History {
    pub(super) fn open(lines: Option<u64>) -> Self {
        let opened = tether_desktop::storage::support_dir().map(|dir| {
            let root = dir.join("SessionHistory");
            let store = Store::open(&root).map_err(|error| error.to_string())?;
            crate::platform::exclude_from_backup(&root.join("GPUI"))?;
            Ok::<_, String>(store)
        });
        let (store, problem) = match opened {
            Some(Ok(store)) => (Some(store), None),
            Some(Err(error)) => (None, Some(error)),
            None => (None, Some("Application support directory is unavailable.".into())),
        };
        Self { store, panes: HashMap::new(), problem: Arc::new(Mutex::new(problem)), lines }
    }

    pub(crate) fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap().clone()
    }

    pub(crate) fn report_problem(&self, problem: String) {
        *self.problem.lock().unwrap() = Some(problem);
    }

    pub(crate) fn closed(&self) -> &[Tab] {
        self.store.as_ref().map(Store::closed).unwrap_or_default()
    }
}

impl Desktop {
    pub(crate) fn history_launch(&mut self, id: PaneId) -> Option<Launch> {
        let store = self.history.store.as_ref();
        let host = self.hosts.iter().find(|host| Some(&host.id) == self.host_of.get(&id))?;
        let record = match self.history.panes.entry(id) {
            std::collections::hash_map::Entry::Occupied(record) => record.into_mut(),
            std::collections::hash_map::Entry::Vacant(slot) => slot.insert(Record {
                target: Target::of(host, self.library.as_ref())?,
                terminal: Terminal {
                    archive: store.map(|_| Archive::new()),
                    pinned: None,
                    directory: None,
                },
                restored: false,
            }),
        };
        let store = store?;
        let launch = Launch {
            directory: record.terminal.directory.clone(),
            archive: record.terminal.archive.map(|archive| (store.path(archive), archive.legacy)),
            lines: self.history.lines,
            problem: self.history.problem.clone(),
        };
        self.persist_history();
        Some(launch)
    }

    pub(crate) fn session_target_matches(&self, id: PaneId, host: &Host) -> bool {
        self.history.panes.get(&id).is_some_and(|record| {
            Target::of(host, self.library.as_ref()).as_ref() == Some(&record.target)
        })
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn edit_target(&self, id: PaneId) -> Option<&Target> {
        self.history.panes.get(&id).map(|record| &record.target)
    }

    pub(crate) fn persist_history(&mut self) {
        if self.history.store.is_none() {
            return;
        }
        let open = self
            .workspaces
            .pages()
            .iter()
            .enumerate()
            .filter_map(|(index, workspace)| {
                self.tab_snapshot(workspace, index, &workspace.terminals)
            })
            .collect();
        if let Some(store) = &mut self.history.store
            && let Err(error) = store.save(open)
        {
            *self.history.problem.lock().unwrap() = Some(error.to_string());
        }
    }

    pub(crate) fn checkpoint_for_quit(&mut self) {
        if self.plugins.shutting_down {
            return;
        }
        self.persist_history();
        self.plugins.shutdown();
        for pane in self.panes.values_mut() {
            pane.close();
        }
    }

    fn tab_snapshot(&self, workspace: &Workspace, index: usize, ids: &[PaneId]) -> Option<Tab> {
        let target = &self.history.panes.get(ids.first()?)?.target;
        let terminals = ids
            .iter()
            .map(|id| {
                let record = self.history.panes.get(id)?;
                if &record.target != target {
                    return None;
                }
                Some(Terminal {
                    archive: record.terminal.archive,
                    pinned: self.pinned.get(id).cloned(),
                    directory: self
                        .panes
                        .get(id)
                        .and_then(|pane| pane.directory.clone())
                        .or_else(|| record.terminal.directory.clone()),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Tab {
            target: target.clone(),
            name: if ids.len() == 1 && workspace.terminals.len() > 1 {
                self.titles.get(&ids[0]).cloned().unwrap_or_else(|| workspace.name.clone())
            } else {
                workspace.name.clone()
            },
            index,
            terminals,
            focused: ids.iter().position(|id| *id == workspace.focused).unwrap_or(0),
            layout: workspace.layout.as_ref().and_then(|layout| Layout::capture(layout, ids)),
        })
    }

    pub(super) fn remember_terminal(&mut self, id: PaneId) {
        if !self.panes.contains_key(&id)
            && !self.history.panes.get(&id).is_some_and(|record| record.restored)
        {
            return;
        }
        let workspace = self.workspaces.containing(id).map(|workspace| workspace.id);
        self.remember(workspace, Some(id));
    }

    pub(super) fn remember_page(&mut self, page: WorkspaceId) {
        self.remember(Some(page), None);
    }

    fn remember(&mut self, page: Option<WorkspaceId>, only: Option<PaneId>) {
        let Some((index, workspace)) = self
            .workspaces
            .pages()
            .iter()
            .enumerate()
            .find(|(_, workspace)| Some(workspace.id) == page)
        else {
            return;
        };
        let single = only.map(|id| [id]);
        let ids = single.as_ref().map(|ids| ids.as_slice()).unwrap_or(&workspace.terminals);
        if let Some(tab) = self.tab_snapshot(workspace, index, ids)
            && let Some(store) = &mut self.history.store
        {
            store.remember(tab);
        }
    }

    pub(crate) fn history_host(&self, target: &Target) -> Option<&Host> {
        self.hosts.iter().find(|host| {
            host.id == target.host
                && host.route_problem().is_none()
                && Target::of(host, self.library.as_ref()).as_ref() == Some(target)
        })
    }

    pub(crate) fn reopen_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((index, host)) = self
            .history
            .closed()
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, tab)| Some((index, self.history_host(&tab.target)?.clone())))
        else {
            return;
        };
        let Some(store) = &mut self.history.store else { return };
        let tab = store.take(index);
        self.open_tab_record(tab, host, None, window, cx);
    }

    fn open_tab_record(
        &mut self,
        tab: Tab,
        host: Host,
        handoff: Option<&serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneId {
        let ids: Vec<_> = tab
            .terminals
            .into_iter()
            .enumerate()
            .map(|(index, mut terminal)| {
                let id = self.new_terminal_id();
                self.host_of.insert(id, host.id.clone());
                if let Some(page) = handoff {
                    terminal.archive = self.history.store.as_ref().map(|_| Archive::new());
                    let states = plugin_states(&page["terminals"][index]["attachments"]);
                    if !states.is_empty() {
                        self.handoff_plugins.insert(id, states);
                    }
                }
                if let Some(pinned) = &terminal.pinned {
                    self.pinned.insert(id, pinned.clone());
                }
                self.history
                    .panes
                    .insert(id, Record { target: tab.target.clone(), terminal, restored: true });
                id
            })
            .collect();
        let focused = ids.get(tab.focused).copied().unwrap_or(ids[0]);
        let layout = tab
            .layout
            .and_then(|layout| layout.restore(&ids))
            .filter(|layout| layout.contains(focused));
        self.current = host.id.clone();
        self.workspaces.reopening(tab.index, tab.name, ids.clone(), focused, layout);
        self.persist_history();
        if host.is_local() {
            for id in ids {
                self.start_shell(id, window, cx);
            }
        } else {
            self.restore_remote(ids, host, window, cx);
        }
        focused
    }

    pub(crate) fn handoff_snapshot(&self) -> serde_json::Value {
        let mut pages = Vec::new();
        let mut selected = 0;
        for (index, workspace) in self.workspaces.pages().iter().enumerate() {
            let Some(tab) = self.tab_snapshot(workspace, index, &workspace.terminals) else {
                continue;
            };
            if self.workspaces.selected().is_some_and(|id| workspace.terminals.contains(&id)) {
                selected = pages.len();
            }
            let names: Vec<_> = workspace
                .terminals
                .iter()
                .map(|id| self.titles.get(id).cloned().unwrap_or_else(|| "Terminal".into()))
                .collect();
            let mut page = tab.handoff(&names);
            for (index, id) in workspace.terminals.iter().enumerate() {
                page["terminals"][index]["attachments"] =
                    serde_json::Value::Array(self.plugin_handoff(*id));
            }
            pages.push(page);
        }
        serde_json::json!({"pages":pages,"selected":selected})
    }

    /// The pages of a workspace handed over, each on a host this library
    /// has. `quiet` says nothing when none could open: a saved workspace
    /// whose hosts have not arrived yet waits for them unannounced.
    pub(crate) fn open_handoff(
        &mut self,
        snapshot: &serde_json::Value,
        quiet: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pages) = snapshot["pages"].as_array() else { return false };
        let wanted = snapshot["selected"].as_u64();
        let mut focus = None;
        let mut opened = false;
        let mut remaining = 64;
        for (index, page) in pages.iter().take(64).enumerate() {
            let Some(id) = page["hostID"].as_str() else { continue };
            let Some(host) = self
                .hosts
                .iter()
                .find(|host| host.id.eq_ignore_ascii_case(id) && host.route_problem().is_none())
                .cloned()
            else {
                continue;
            };
            let Some(target) = Target::of(&host, self.library.as_ref()) else { continue };
            let Some(tab) = Tab::from_handoff(page, target, self.workspaces.pages().len()) else {
                continue;
            };
            if tab.terminals.len() > remaining {
                continue;
            }
            remaining -= tab.terminals.len();
            let pane = self.open_tab_record(tab, host, Some(page), window, cx);
            if Some(index as u64) == wanted {
                focus = Some(pane);
            }
            opened = true;
        }
        if let Some(focus) = focus {
            self.focus_terminal(focus);
        }
        if opened {
            window.activate_window();
            window.focus(&self.focus, cx);
            self.sync(cx);
        } else if !quiet {
            self.notice(
                "Could Not Open Workspace",
                "None of its hosts are available in this library.",
                window,
            );
        }
        opened
    }
}

fn plugin_states(value: &serde_json::Value) -> Vec<(String, Vec<u8>)> {
    use base64::Engine;
    value
        .as_array()
        .into_iter()
        .flatten()
        .take(32)
        .filter_map(|item| {
            let id = item["pluginID"].as_str()?.to_owned();
            let text = item["state"].as_str()?;
            if id.len() > 128 || text.len() > 22_000 {
                return None;
            }
            let data = base64::engine::general_purpose::STANDARD.decode(text).ok()?;
            (data.len() <= 16 * 1024).then_some((id, data))
        })
        .collect()
}
