//! Adapts the desktop's tab lifecycle to the SDK's history writer.

use std::sync::{Arc, Mutex};

use gpui::{Context, Window};
use tether_desktop_core::history::{Archive, Layout, Store, Tab, Target, Terminal};
use tether_desktop_core::hosts::Host;
use tether_desktop_core::split::PaneId;
use tether_desktop_core::workspaces::{Workspace, WorkspaceId};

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
        let opened = tether_desktop_core::storage::support_dir().map(|dir| {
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
    pub(crate) fn history_launch(&mut self, id: PaneId) -> Option<Launch> {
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
            history.terminal.archive.map(|archive| (store.path(archive), archive.legacy)),
            self.history.lines,
            self.history.problem.clone(),
        );
        self.persist_history();
        Some(launch)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn edit_target(&self, id: PaneId) -> Option<&Target> {
        self.history_of(id).map(|history| &history.target)
    }

    pub(crate) fn persist_history(&mut self) {
        self.save_history(false);
    }

    /// The open tabs, written for the next launch; with each plugin's
    /// state when `with_plugins`, which only a quit asks for.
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
            attachments: if plugins { self.plugin_handoff(id) } else { Vec::new() },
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
        self.open_tab_record(tab, host, false, window, cx);
    }

    /// A tab from history or from another device, its terminals connecting.
    /// One `handed` over starts new archives: another device's are not here.
    pub(super) fn open_tab_record(
        &mut self,
        tab: Tab,
        host: Host,
        handed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneId {
        let ids: Vec<_> = tab
            .terminals
            .into_iter()
            .map(|terminal| self.restored_terminal(&host, &tab.target, terminal, handed))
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
        focused
    }

    /// A terminal of a tab reopened: its name, its history, and the plugin
    /// states it is given once its session is up.
    fn restored_terminal(
        &mut self,
        host: &Host,
        target: &Target,
        mut terminal: Terminal,
        handed: bool,
    ) -> PaneId {
        let id = self.terminals.create(&host.id);
        if handed {
            terminal.archive = self.history.store.as_ref().map(|_| Archive::new());
        }
        let states = super::handoff::plugin_states(&std::mem::take(&mut terminal.attachments));
        let pinned = terminal.pinned.clone();
        let history = HistoryRecord { target: target.clone(), terminal, restored: true };
        if let Some(record) = self.terminals.get_mut(id) {
            record.names.pinned = pinned;
            record.history = Some(history);
            record.handoff = states;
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
        let dialog = tether_desktop_core::dialog::Dialog::notice(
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
