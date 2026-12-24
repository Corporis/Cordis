//! Adapts the desktop's tab lifecycle to the SDK's history writer.

use std::sync::{Arc, Mutex};

use cordis_desktop_core::history::{Archive, Layout, Store, Tab, Target, Terminal};
use cordis_desktop_core::hosts::Host;
use cordis_desktop_core::split::PaneId;
use cordis_desktop_core::workspaces::{Workspace, WorkspaceId};
use gpui::{Context, Window};

use super::Desktop;
use crate::connect::Launch;

pub(crate) struct History {
    store: Option<Store>,
    problem: Arc<Mutex<Option<String>>>,
    pub(crate) lines: Option<u64>,
}

/// A terminal's entry in its tab's history.
pub(crate) struct HistoryRecord {
    target: Target,
    terminal: Terminal,
    /// Reopened from history: closing it again remembers it, screen or not.
    restored: bool,
}

impl History {
    pub(super) fn open(lines: Option<u64>) -> Self {
        let opened = cordis_desktop_core::storage::support_dir().map(|dir| {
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
        Self { store, problem: Arc::new(Mutex::new(problem)), lines }
    }

    pub(crate) fn problem(&self) -> Option<String> {
        self.problem.lock().ok().and_then(|problem| problem.clone())
    }

    pub(crate) fn report_problem(&self, problem: String) {
        if let Ok(mut slot) = self.problem.lock() {
            *slot = Some(problem);
        }
    }

    pub(crate) fn closed(&self) -> &[Tab] {
        self.store.as_ref().map(Store::closed).unwrap_or_default()
    }
}

impl Desktop {
    /// What the terminal's next shell starts with: its history's
    /// directory and archive, and the command it was opened to run.
    /// What `id`'s next remote shell starts with: its history, and a marker
    /// no other shell has (`shell_tty::MARKER`), kept to find its tty by.
    pub(crate) fn remote_launch(&mut self, id: PaneId) -> Option<Launch> {
        let marker = cordis_desktop_core::shell_tty::new_marker();
        let terminal = self.terminals.get_mut(id)?;
        terminal.marker = Some(marker.clone());
        let launch = self.history_launch(id).unwrap_or_else(|| {
            Launch::new(None, None, self.history.lines, self.history.problem.clone())
        });
        let host = self.terminals.host(id);
        let wanted = self
            .continued
            .iter()
            .find(|mac| Some(mac.host.id.as_str()) == host)
            .and_then(|mac| mac.terminal.clone());
        Some(launch.marked(marker).showing(wanted))
    }

    pub(crate) fn history_launch(&mut self, id: PaneId) -> Option<Launch> {
        let command = self.terminals.get(id).and_then(|terminal| terminal.command.clone());
        let launch = self.recorded_launch(id);
        let Some(command) = command else { return launch };
        let mut launch = launch.unwrap_or_else(|| {
            Launch::new(None, None, self.history.lines, self.history.problem.clone())
        });
        launch.command = Some(command);
        Some(launch)
    }

    fn recorded_launch(&mut self, id: PaneId) -> Option<Launch> {
        let host_id = self.terminals.host(id);
        let host = self.hosts.iter().find(|host| Some(host.id.as_str()) == host_id)?;
        let target = Target::of(host, self.library.as_ref());
        let store = self.history.store.as_ref();
        let record = self.terminals.get_mut(id)?;
        if record.history.is_none() {
            record.history = Some(HistoryRecord {
                target: target?,
                terminal: Terminal {
                    archive: store.map(|_| Archive::new()),
                    pinned: None,
                    directory: None,
                    attachments: Vec::new(),
                },
                restored: false,
            });
        }
        let history = record.history.as_ref()?;
        let store = store?;
        let launch = Launch::new(
            history.terminal.directory.clone(),
            history.terminal.archive.map(|archive| store.path(archive)),
            self.history.lines,
            self.history.problem.clone(),
        );
        self.persist_history();
        Some(launch)
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn edit_target(&self, id: PaneId) -> Option<&Target> {
        self.history_of(id).map(|history| &history.target)
    }

    pub(crate) fn persist_history(&mut self) {
        let _doing = cordis_desktop_core::stall::doing("history");
        #[cfg(windows)]
        if self.plugins.shutting_down {
            return;
        }
        self.save_history(cfg!(windows));
    }

    /// The open tabs, written for the next launch; with each plugin's
    /// state when `with_plugins`. Windows also keeps it in its live checkpoints.
    fn save_history(&mut self, with_plugins: bool) {
        if self.history.store.is_none() {
            return;
        }
        let open = self
            .workspaces
            .pages()
            .iter()
            .enumerate()
            .filter_map(|(index, workspace)| {
                self.tab_snapshot(workspace, index, &workspace.terminals, with_plugins)
            })
            .collect();
        if let Some(store) = &mut self.history.store
            && let Err(error) = store.save(open)
        {
            self.history.report_problem(error.to_string());
        }
    }

    pub(crate) fn checkpoint_for_quit(&mut self) {
        if self.plugins.shutting_down {
            return;
        }
        #[cfg(target_os = "macos")]
        crate::platform::keep_frame();
        self.save_history(true);
        self.plugins.shutdown();
        for (_, pane) in self.terminals.lives() {
            pane.close();
        }
    }

    pub(super) fn tab_snapshot(
        &self,
        workspace: &Workspace,
        index: usize,
        ids: &[PaneId],
        with_plugins: bool,
    ) -> Option<Tab> {
        let target = &self.history_of(*ids.first()?)?.target;
        let terminals = ids
            .iter()
            .map(|id| {
                let history = self.history_of(*id).filter(|history| &history.target == target)?;
                Some(self.terminal_snapshot(*id, history, with_plugins))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Tab {
            target: target.clone(),
            name: if ids.len() == 1 && workspace.terminals.len() > 1 {
                self.title_of(ids[0]).unwrap_or_else(|| workspace.name.clone())
            } else {
                workspace.name.clone()
            },
            index,
            terminals,
            focused: ids.iter().position(|id| *id == workspace.focused).unwrap_or(0),
            layout: workspace.layout.as_ref().and_then(|layout| Layout::capture(layout, ids)),
        })
    }

    fn terminal_snapshot(&self, id: PaneId, history: &HistoryRecord, plugins: bool) -> Terminal {
        Terminal {
            archive: history.terminal.archive,
            pinned: self.terminals.get(id).and_then(|terminal| terminal.names.pinned.clone()),
            directory: self
                .terminals
                .live(id)
                .and_then(|pane| pane.directory.clone())
                .or_else(|| history.terminal.directory.clone()),
            attachments: if plugins { self.plugin_states(id) } else { Vec::new() },
        }
    }

    fn history_of(&self, id: PaneId) -> Option<&HistoryRecord> {
        self.terminals.get(id)?.history.as_ref()
    }

    /// The chip's title, for any host's terminal.
    pub(crate) fn title_of(&self, id: PaneId) -> Option<String> {
        self.terminals.get(id)?.names.title.clone()
    }

    pub(super) fn remember_terminal(&mut self, id: PaneId) {
        if self.terminals.live(id).is_none()
            && !self.history_of(id).is_some_and(|history| history.restored)
        {
            return;
        }
        let workspace = self.workspaces.containing(id).map(|workspace| workspace.id);
        self.remember(workspace, Some(id));
    }

    pub(super) fn remember_page(&mut self, page: WorkspaceId) {
        self.remember(Some(page), None);
    }

    /// A closed tab, kept with its plugins' states so Restore Tab gives
    /// them back.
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
        if let Some(tab) = self.tab_snapshot(workspace, index, ids, true)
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
        self.open_tab_record(tab, host, window, cx);
    }

    /// At launch, when Settings ▸ History asks: the tabs open when the app
    /// last quit, in their order, each on its host as the library has it
    /// now. One whose host is gone or changed stays in Reopen Closed Tab.
    /// `false` when none was opened.
    pub(crate) fn reopen_left_open(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(store) = &mut self.history.store else { return false };
        let left = store.take_left_open();
        let mut opened = false;
        for tab in left {
            match self.history_host(&tab.target).cloned() {
                Some(host) => {
                    self.open_tab_record(tab, host, window, cx);
                    opened = true;
                }
                None => {
                    if let Some(store) = &mut self.history.store {
                        store.remember(tab);
                    }
                }
            }
        }
        opened
    }

    /// A tab from history, its terminals connecting.
    fn open_tab_record(
        &mut self,
        tab: Tab,
        host: Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<_> = tab
            .terminals
            .into_iter()
            .map(|terminal| self.restored_terminal(&host, &tab.target, terminal))
            .collect();
        let focused = ids.get(tab.focused).copied().unwrap_or(ids[0]);
        let layout = tab
            .layout
            .and_then(|layout| layout.restore(&ids))
            .filter(|layout| layout.contains(focused));
        self.current = host.id.clone();
        self.workspaces =
            self.workspaces.reopening(tab.index, tab.name, ids.clone(), focused, layout);
        self.persist_history();
        self.connect_terminals(ids, host, window, cx);
    }

    /// A terminal of a tab reopened: its name, its history, and the plugin
    /// states it is given once its session is up.
    fn restored_terminal(
        &mut self,
        host: &Host,
        target: &Target,
        mut terminal: Terminal,
    ) -> PaneId {
        let id = self.terminals.create(&host.id);
        let states = plugin_states(&std::mem::take(&mut terminal.attachments));
        let pinned = terminal.pinned.clone();
        let history = HistoryRecord { target: target.clone(), terminal, restored: true };
        if let Some(record) = self.terminals.get_mut(id) {
            record.names.pinned = pinned;
            record.history = Some(history);
            record.plugin_states = states;
        }
        id
    }

    /// Says once, for each terminal, that its history archive stopped being
    /// written, naming the host. Settings ▸ History shows it too.
    pub(crate) fn check_history(&mut self, id: PaneId, cx: &mut Context<Self>) {
        let Some(problem) = self.terminals.live(id).and_then(|pane| pane.session.history_error())
        else {
            return;
        };
        let Some(record) = self.terminals.get_mut(id).filter(|record| !record.told.history) else {
            return;
        };
        record.told.history = true;
        self.history.report_problem(problem.clone());
        let host = self.host_name(id);
        let dialog = cordis_desktop_core::dialog::Dialog::notice(
            format!("History Stopped for {host}"),
            format!("This terminal's history is no longer being saved. {problem}"),
        );
        self.tell(dialog, cx);
    }

    /// The name a terminal's host is shown by.
    pub(crate) fn host_name(&self, id: PaneId) -> String {
        let host = self.terminals.host(id);
        self.hosts
            .iter()
            .find(|candidate| Some(candidate.id.as_str()) == host)
            .map_or_else(|| host.unwrap_or_default().to_owned(), Host::display_name)
    }
}

/// The plugin states kept for a terminal, checked as anything read back
/// from disk is: so many, each named, and none larger than a plugin may keep.
fn plugin_states(attachments: &[serde_json::Value]) -> Vec<(String, Vec<u8>)> {
    use base64::Engine;
    let limit = crate::plugin_host::MAX_PLUGIN_STATE;
    attachments
        .iter()
        .take(32)
        .filter_map(|item| {
            let id = item["pluginID"].as_str()?.to_owned();
            let text = item["state"].as_str()?;
            if id.len() > 128 || text.len() > limit.div_ceil(3) * 4 {
                return None;
            }
            let data = base64::engine::general_purpose::STANDARD.decode(text).ok()?;
            (data.len() <= limit).then_some((id, data))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_state_larger_than_a_plugin_may_keep_is_left_out() {
        use base64::Engine;
        let encode = |n| base64::engine::general_purpose::STANDARD.encode(vec![7u8; n]);
        let limit = crate::plugin_host::MAX_PLUGIN_STATE;
        let kept = serde_json::json!({"pluginID":"tmux","state":encode(limit)});
        let large = serde_json::json!({"pluginID":"files","state":encode(limit + 1)});
        let states = plugin_states(&[kept, large]);
        assert_eq!(states.len(), 1);
        assert_eq!(states[0].0, "tmux");
    }
}
