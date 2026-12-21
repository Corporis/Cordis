//! What the chosen rows offer (`EntryMenu`): open, Quick Look, download,
//! show in Finder, rename, copy or insert their paths, delete; clicks that choose them; and
//! the keys that move through the list.

use std::sync::Arc;

use cordis_plugin::{FileEntry, FileKind, MenuItem, TransferError, text};

use crate::model::{Ask, Inner, Reach, lock};
use crate::paths::{join, parent};
use crate::selection::Selection;
use crate::transfers::Direction;

/// A click on a row: ⌘ chooses one more or one fewer, ⇧ a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Click {
    pub toggle: bool,
    pub extend: bool,
    pub double: bool,
}

/// Where keyboard navigation moves the selection in the filtered listing.
#[derive(Clone, Copy)]
pub enum SelectionMove {
    Relative(isize),
    First,
    Last,
}

/// One command of a row's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAction {
    QuickLook,
    Open,
    Download,
    /// Finder or File Explorer, for a file on this machine.
    ShowLocally,
    Rename,
    CopyPath,
    InsertPath,
    Delete,
}

impl RowAction {
    fn title(self) -> &'static str {
        match self {
            Self::QuickLook => "Quick Look",
            Self::Open => "Open",
            Self::Download => "Download…",
            Self::ShowLocally => text::SHOW_IN_FILE_MANAGER,
            Self::Rename => "Rename",
            Self::CopyPath => "Copy Path",
            Self::InsertPath => "Insert Path",
            Self::Delete => "Delete…",
        }
    }
}

fn is_file(entry: &FileEntry) -> bool {
    matches!(entry.kind, FileKind::File | FileKind::Link)
}

/// The menu for the chosen `entries`, in groups: what they show, what they
/// are called, and removing them. `None` is a separator. A folder downloads
/// with what is in it; Open, Show in Finder and Rename are for one row.
pub fn row_actions(entries: &[FileEntry], reach: Reach) -> Vec<Option<RowAction>> {
    let single = match entries {
        [entry] => Some(entry),
        _ => None,
    };
    let mut actions = Vec::new();
    if entries.iter().any(is_file) {
        actions.push(Some(RowAction::QuickLook));
    }
    if single.is_some_and(|entry| !is_file(entry) || reach.editing) {
        actions.push(Some(RowAction::Open));
    }
    if entries.iter().any(|entry| is_file(entry) || entry.kind == FileKind::Directory) {
        actions.push(Some(RowAction::Download));
    }
    if single.is_some() && reach.on_this_machine {
        actions.push(Some(RowAction::ShowLocally));
    }
    if !actions.is_empty() {
        actions.push(None);
    }
    if single.is_some() {
        actions.push(Some(RowAction::Rename));
    }
    actions.extend([RowAction::CopyPath, RowAction::InsertPath].map(Some));
    actions.extend([None, Some(RowAction::Delete)]);
    actions
}

impl Inner {
    /// A click on a row selects it; a folder opens. A double-click opens a
    /// file in this Mac's editor for it.
    pub fn open_row(self: &Arc<Self>, path: String, externally: bool) {
        let Some(entry) = lock(&self.state).entry(&path) else { return };
        self.select(&path);
        self.spawn(|this| Box::pin(async move { this.open_entry(entry, externally).await }));
    }

    async fn open_entry(self: &Arc<Self>, entry: FileEntry, externally: bool) {
        match entry.kind {
            FileKind::Directory => self.list(entry.path).await,
            FileKind::File | FileKind::Link if externally => self.edit(entry).await,
            // Quick Look is Space's, as in Finder. Where there is no
            // previewer the click shows what it can under the list.
            FileKind::File if !self.host.can_quick_look() => self.preview_entry(entry).await,
            FileKind::File => {}
            FileKind::Link | FileKind::Other => self.open_link_entry(entry).await,
        }
    }

    /// A link is what it points at: a folder opens, a file is shown.
    async fn open_link_entry(self: &Arc<Self>, entry: FileEntry) {
        let Some(files) = self.shelf_or_fail() else { return };
        match files.stat(entry.path).await {
            Ok(target) if target.kind == FileKind::Directory => self.list(target.path).await,
            Ok(target) if !self.host.can_quick_look() => self.preview_entry(target).await,
            Ok(_) => {}
            Err(error) => self.fail(&error),
        }
    }

    /// A click with ⌘ or ⇧ changes which rows are chosen and opens nothing;
    /// a plain one is [`Self::open_row`].
    pub fn click_row(self: &Arc<Self>, path: String, click: Click) {
        let mut state = lock(&self.state);
        let chosen = if click.toggle {
            state.selection.toggled(&path)
        } else if click.extend {
            let listed: Vec<String> = state.listed().map(|entry| entry.path.clone()).collect();
            state.selection.extended(&path, &listed)
        } else {
            drop(state);
            self.open_row(path, click.double);
            return;
        };
        state.selection = chosen;
        drop(state);
        self.host.refresh();
    }

    pub fn select(&self, path: &str) {
        lock(&self.state).selection = Selection::only(path);
        self.host.refresh();
    }

    /// The row the keys move from.
    pub fn selected(&self) -> Option<FileEntry> {
        let state = lock(&self.state);
        let lead = state.selection.lead()?;
        state.listed().find(|entry| entry.path == lead).cloned()
    }

    pub fn listed_index(&self, path: &str) -> Option<usize> {
        lock(&self.state).listed().position(|entry| entry.path == path)
    }

    /// ⌘C: the chosen rows' paths. `false` when none is chosen.
    pub fn copy_chosen(&self) -> bool {
        let chosen = self.chosen();
        if !chosen.is_empty() {
            self.copy_paths(&chosen);
        }
        !chosen.is_empty()
    }

    /// Every chosen row, in listing order.
    pub fn chosen(&self) -> Vec<FileEntry> {
        let state = lock(&self.state);
        state.listed().filter(|entry| state.selection.contains(&entry.path)).cloned().collect()
    }

    /// Moves the selection `delta` rows through what is on screen: one row.
    pub fn move_selection(&self, delta: isize) {
        self.navigate_selection(SelectionMove::Relative(delta), false);
    }

    /// Returns the visible row index so the browser can keep it on screen.
    pub fn navigate_selection(&self, movement: SelectionMove, extend: bool) -> Option<usize> {
        let mut state = lock(&self.state);
        let paths: Vec<String> = state.listed().map(|entry| entry.path.clone()).collect();
        let last = paths.len().checked_sub(1)?;
        let lead = state.selection.lead();
        let here = lead.and_then(|lead| paths.iter().position(|path| path == lead));
        let next = match movement {
            SelectionMove::First => 0,
            SelectionMove::Last => last,
            SelectionMove::Relative(delta) => match here {
                Some(index) => index.saturating_add_signed(delta).min(last),
                None if delta < 0 => last,
                None => 0,
            },
        };
        state.selection = if extend {
            state.selection.extended(&paths[next], &paths)
        } else {
            Selection::only(&paths[next])
        };
        drop(state);
        self.host.refresh();
        Some(next)
    }

    /// ⌘↓, Return on a match: the selection opens.
    pub fn open_selected(self: &Arc<Self>) -> bool {
        let Some(entry) = self.selected() else { return false };
        self.open_row(entry.path, true);
        true
    }

    /// → on a folder goes into it.
    pub fn descend(self: &Arc<Self>) {
        if let Some(entry) = self.selected().filter(|entry| entry.kind == FileKind::Directory) {
            self.go(entry.path);
        }
    }

    /// A right click: on a chosen row the menu is for every chosen row;
    /// on another, that row is chosen alone. The menu is at the pointer.
    pub fn row_menu(self: &Arc<Self>, path: String) {
        if lock(&self.state).entry(&path).is_none() {
            return;
        }
        if !lock(&self.state).selection.contains(&path) {
            self.select(&path);
        }
        self.show_row_menu(self.chosen(), None);
    }

    /// Opens the same actions for the current selection from the keyboard.
    pub fn selection_menu(self: &Arc<Self>, x: f32, y: f32) {
        let entries = self.chosen();
        if !entries.is_empty() {
            self.show_row_menu(entries, Some((x, y)));
        }
    }

    fn show_row_menu(self: &Arc<Self>, entries: Vec<FileEntry>, position: Option<(f32, f32)>) {
        let actions = row_actions(&entries, self.reach());
        let items = actions
            .iter()
            .map(|action| {
                action.map_or(MenuItem::Separator, |action| MenuItem::item(action.title()))
            })
            .collect();
        let chosen = match position {
            Some((x, y)) => self.host.menu_at(x, y, items),
            None => self.host.menu(items),
        };
        self.spawn(|this| {
            Box::pin(async move {
                if let Some(Some(action)) = chosen.await.and_then(|index| actions.get(index)) {
                    this.act(*action, entries).await;
                }
            })
        });
    }

    pub async fn act(self: &Arc<Self>, action: RowAction, entries: Vec<FileEntry>) {
        match (action, entries.as_slice()) {
            (RowAction::QuickLook, _) => self.look_all(entries).await,
            (RowAction::Open, [entry]) => self.open_entry(entry.clone(), true).await,
            (RowAction::Download, _) => self.download(entries).await,
            (RowAction::ShowLocally, [entry]) => self.show_locally(entry).await,
            (RowAction::Rename, [entry]) => self.begin_rename(&entry.path),
            (RowAction::CopyPath, _) => self.copy_paths(&entries),
            (RowAction::InsertPath, _) => self.insert_paths(&entries),
            (RowAction::Delete, _) => self.delete(entries).await,
            (RowAction::Open | RowAction::ShowLocally | RowAction::Rename, _) => {}
        }
    }

    /// The paths typed at the shell's prompt, each one word, a space after.
    pub fn insert_paths(&self, entries: &[FileEntry]) {
        let paths: Vec<_> = entries.iter().map(|entry| entry.path.clone()).collect();
        self.surface.paste_paths(&paths);
        self.surface.focus();
    }

    pub fn begin_rename(&self, path: &str) {
        let mut state = lock(&self.state);
        state.selection = Selection::only(path);
        state.renaming = Some(path.to_owned());
        drop(state);
        self.host.refresh();
    }

    pub fn rename(self: &Arc<Self>, path: String, name: String) {
        self.spawn(|this| Box::pin(async move { this.rename_now(path, name).await }));
    }

    /// Gives the entry a new name in its directory. A name that is taken
    /// is refused, not replaced: a rename is not the place to lose a file.
    pub async fn rename_now(self: &Arc<Self>, path: String, name: String) {
        let current = {
            let mut state = lock(&self.state);
            state.renaming = None;
            state.entry(&path)
        };
        self.host.refresh();
        let name = name.trim();
        let Some(current) = current else { return };
        let unchanged = name == current.name || name == text::display(&current.name);
        if name.is_empty() || unchanged || name.contains('/') || matches!(name, "." | "..") {
            return;
        }
        let Some(files) = self.shelf_or_fail() else { return };
        if cfg!(windows) && files.on_this_machine() && name.contains('\\') {
            return;
        }
        let directory = parent(&path);
        let target = join(&directory, name);
        if let Err(error) = files.rename(path, target.clone()).await {
            self.fail(&error);
            return;
        }
        self.reload_now().await;
        self.select(&target);
    }

    pub fn end_rename(&self) {
        lock(&self.state).renaming = None;
        self.host.refresh();
    }

    /// Delete…, or the Delete key: asked first, then gone. A directory goes
    /// with everything in it; a link goes as a link.
    pub fn request_delete(self: &Arc<Self>) {
        let entries = self.chosen();
        if !entries.is_empty() {
            self.spawn(|this| Box::pin(async move { this.delete(entries).await }));
        }
    }

    pub async fn delete(self: &Arc<Self>, entries: Vec<FileEntry>) {
        let title = match entries.as_slice() {
            [] => return,
            [only] => format!("Delete “{}”?", text::display(&only.name)),
            many => format!("Delete {} items?", many.len()),
        };
        if !self.host.confirm(&title, "Delete").await {
            return;
        }
        let Some(files) = self.shelf_or_fail() else { return };
        // One row at a time, as a copy has: how far through it is, and Stop.
        // A failure stays on its row, saying why; a Stop ends the rest too.
        for entry in &entries {
            let path = entry.path.clone();
            let removed = self
                .transfer(&entry.name, Direction::Delete, 0, None, |transfer| {
                    files.remove(path, transfer)
                })
                .await;
            if removed == Err(TransferError::Stopped) {
                break;
            }
        }
        let here = lock(&self.state).directory.clone();
        self.list(here.unwrap_or_else(|| parent(&entries[0].path))).await;
    }

    /// The question the view should put next, taken once.
    pub fn take_ask(&self) -> Option<Ask> {
        lock(&self.state).ask.take()
    }

    /// What the person chose for `ask`. `None` is Cancel.
    pub fn answer(self: &Arc<Self>, ask: Ask, chosen: Option<Vec<String>>) {
        let Some(chosen) = chosen.filter(|chosen| !chosen.is_empty()) else { return };
        self.spawn(|this| {
            Box::pin(async move {
                match ask {
                    Ask::Upload { directory } => {
                        this.upload_into(chosen, directory).await;
                    }
                    Ask::SaveTo { entries } => {
                        let folder = chosen.into_iter().next().unwrap_or_default();
                        this.save_into(entries, folder).await;
                    }
                }
            })
        });
    }
    /// What Copy Path copies: one native path per line.
    fn copy_paths(&self, entries: &[FileEntry]) {
        let files = self.shelf();
        let paths: Vec<_> = entries
            .iter()
            .map(|entry| {
                files
                    .as_ref()
                    .map_or_else(|| entry.path.clone(), |files| files.clipboard_path(&entry.path))
            })
            .collect();
        self.host.copy_text(paths.join("\n"));
    }
}
