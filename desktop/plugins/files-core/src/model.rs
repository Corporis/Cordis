//! The browser on one terminal: where it is, what that directory holds,
//! and what a printed path resolves to.
//!
//! Listing waits until the inspector is shown. The shell's directory is
//! followed when it changes; a directory the person opened stays until then.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use cordis_plugin::text;
use cordis_plugin::{BoxFuture, FileEntry, FileKind, FileShelf, Host, Pointed, Surface};

use crate::paths::Base;
use crate::paths::{beside, candidates, free_name, join, parent};
use crate::selection::Selection;
use crate::transfers::Transfers;

/// A preview reads this much and then stops. Larger files stay where they are.
pub const PREVIEW_LIMIT: u64 = 256 * 1024;

/// How often the shell's directory is noticed while the browser is open.
const FOLLOW: Duration = Duration::from_secs(1);

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn sort_entries(mut entries: Vec<FileEntry>) -> Vec<FileEntry> {
    entries.sort_by(|left, right| {
        let folders = (right.kind == FileKind::Directory).cmp(&(left.kind == FileKind::Directory));
        folders.then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    entries
}

/// A local path the view has to ask the person for (`DownloadPicker`,
/// the Upload… importer). The view opens the panel; the answer comes back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Files to send into `directory` on the far side.
    Upload { directory: String },
    /// A folder to save `entries` into.
    SaveTo { entries: Vec<FileEntry> },
}

/// One row the view paints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub path: String,
    pub name: String,
    pub directory: bool,
    pub hidden: bool,
    pub selected: bool,
    pub depth: usize,
    pub expanded: bool,
}

/// What the view paints. Taken under one lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
    pub directory: Option<String>,
    /// How many rows there are. The view asks for the ones it draws.
    pub count: usize,
    /// There are entries before applying the hidden and name filters.
    pub has_entries: bool,
    pub loading: bool,
    pub problem: Option<String>,
    pub hidden: bool,
    /// Back has somewhere to go.
    pub can_go_back: bool,
    pub preview: Option<String>,
    pub editing_problem: Option<String>,
    pub renaming: Option<String>,
    /// The find field's text while it is open.
    pub query: Option<String>,
    pub find_base: Option<Base>,
    pub find_ticket: u64,
    pub asking: bool,
}

#[derive(Default)]
pub struct State {
    pub directory: Option<String>,
    /// Open branches in preorder, including hidden entries for the filter.
    pub entries: Vec<FileEntry>,
    expanded: BTreeMap<String, u64>,
    next_branch: u64,
    /// The shell directory last followed. A change is a move.
    seen: Option<String>,
    pub loading: bool,
    pub problem: Option<String>,
    pub hidden: bool,
    pub selection: Selection,
    /// Where the browser was, latest last (`FilesTab.history`).
    pub history: Vec<String>,
    pub preview: Option<String>,
    preview_generation: u64,
    generation: u64,
    /// The row whose name is being edited.
    pub renaming: Option<String>,
    pub query: Option<String>,
    pub(crate) find_base: Option<Base>,
    /// Bumped when find opens, so the view puts the keyboard in the field.
    pub find_ticket: u64,
    pub ask: Option<Ask>,
    pub dragged: Option<crate::drag::Dragged>,
}

impl State {
    /// The entries on screen: hidden ones only when asked, and while
    /// finding by name, only the names that hold what was typed.
    pub fn listed(&self) -> impl Iterator<Item = &FileEntry> {
        let needle = self
            .query
            .as_deref()
            .filter(|_| self.find_base == Some(Base::Here))
            .map(|query| query.trim().to_lowercase());
        let show_hidden =
            self.hidden || needle.as_deref().is_some_and(|needle| needle.starts_with('.'));
        // Descendants follow their parent in the listing. Skip the entire
        // branch of a Windows hidden folder, including its ordinary files.
        let mut hidden_branch: Option<&str> = None;
        self.entries.iter().filter(move |entry| {
            if !show_hidden {
                if hidden_branch.is_some_and(|parent| {
                    entry.path.strip_prefix(parent).is_some_and(|tail| tail.starts_with('/'))
                }) {
                    return false;
                }
                hidden_branch = None;
                if entry.hidden
                    || self.relative_path(entry).split('/').any(|part| part.starts_with('.'))
                {
                    if entry.kind == FileKind::Directory {
                        hidden_branch = Some(&entry.path);
                    }
                    return false;
                }
            }
            needle
                .as_deref()
                .is_none_or(|needle| text::display(&entry.name).to_lowercase().contains(needle))
        })
    }

    fn relative_path<'a>(&self, entry: &'a FileEntry) -> &'a str {
        entry
            .path
            .strip_prefix(self.directory.as_deref().unwrap_or("/"))
            .unwrap_or(&entry.path)
            .trim_start_matches('/')
    }

    fn rows(&self, range: Range<usize>) -> Vec<Row> {
        self.listed()
            .skip(range.start)
            .take(range.len())
            .map(|entry| Row {
                path: entry.path.clone(),
                name: text::display(&entry.name),
                directory: entry.kind == FileKind::Directory,
                hidden: entry.hidden || entry.name.starts_with('.'),
                depth: self.relative_path(entry).bytes().filter(|byte| *byte == b'/').count(),
                expanded: self.expanded.contains_key(&entry.path),
                selected: self.selection.contains(&entry.path),
            })
            .collect()
    }

    fn face(&self) -> Face {
        Face {
            directory: self.directory.clone(),
            count: self.listed().count(),
            has_entries: !self.entries.is_empty(),
            loading: self.loading,
            problem: self.problem.clone(),
            hidden: self.hidden,
            can_go_back: !self.history.is_empty(),
            preview: self.preview.clone(),
            editing_problem: None,
            renaming: self.renaming.clone(),
            query: self.query.clone(),
            find_base: self.find_base,
            find_ticket: self.find_ticket,
            asking: self.ask.is_some(),
        }
    }

    pub fn entry(&self, path: &str) -> Option<FileEntry> {
        self.entries.iter().find(|entry| entry.path == path).cloned()
    }
}

/// What the browser can do besides list: open a copy in an editor, and show
/// a file in this machine's file manager.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reach {
    pub editing: bool,
    pub on_this_machine: bool,
}

/// The browser. Shared by the attachment, its view, and the work it starts.
pub struct Inner {
    pub host: Arc<dyn Host>,
    pub surface: Arc<dyn Surface>,
    files: Mutex<Option<Arc<dyn FileShelf>>>,
    pub state: Mutex<State>,
    pub transfers: Transfers,
    showing: AtomicBool,
    /// Bumped when the inspector closes, so a watch from the last open stops.
    watch: AtomicU64,
}

impl Inner {
    pub fn new(
        host: Arc<dyn Host>,
        surface: Arc<dyn Surface>,
        files: Option<Arc<dyn FileShelf>>,
    ) -> Self {
        Self {
            host,
            surface,
            files: Mutex::new(files),
            state: Mutex::default(),
            transfers: Transfers::default(),
            showing: AtomicBool::new(false),
            watch: AtomicU64::new(0),
        }
    }

    pub fn shelf(&self) -> Option<Arc<dyn FileShelf>> {
        lock(&self.files).clone()
    }

    /// The file session, or the browser says it is not connected.
    pub fn shelf_or_fail(&self) -> Option<Arc<dyn FileShelf>> {
        let shelf = self.shelf();
        if shelf.is_none() {
            self.fail("Not connected.");
        }
        shelf
    }

    pub fn face(&self) -> Face {
        let mut face = lock(&self.state).face();
        face.editing_problem = self.shelf().and_then(|files| files.editing_problem());
        #[cfg(windows)]
        if face.directory.is_none() && face.problem.is_none() {
            face.loading |= self.showing.load(Ordering::SeqCst);
        }
        face
    }

    /// The rows in `range`, and no others: a long directory costs what is drawn.
    pub fn rows(&self, range: Range<usize>) -> Vec<Row> {
        lock(&self.state).rows(range)
    }

    pub fn spawn(self: &Arc<Self>, work: impl FnOnce(Arc<Self>) -> BoxFuture<()>) {
        self.host.spawn(work(Arc::clone(self)));
    }

    pub fn shown(self: &Arc<Self>, on: bool) {
        self.showing.store(on, Ordering::SeqCst);
        if on {
            self.kick_watch();
            self.reload();
        } else {
            self.watch.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub fn close(&self) {
        self.showing.store(false, Ordering::SeqCst);
        self.watch.fetch_add(1, Ordering::SeqCst);
        *lock(&self.files) = None;
        self.transfers.stop_all();
        let mut state = lock(&self.state);
        state.generation += 1;
        state.preview_generation += 1;
    }

    pub fn connection_restored(self: &Arc<Self>) {
        if self.showing.load(Ordering::SeqCst) {
            self.reload();
        }
    }

    fn kick_watch(self: &Arc<Self>) {
        let ticket = self.watch.fetch_add(1, Ordering::SeqCst) + 1;
        self.spawn(|this| {
            Box::pin(async move {
                loop {
                    this.host.sleep(FOLLOW).await;
                    if this.watch.load(Ordering::SeqCst) != ticket
                        || !this.showing.load(Ordering::SeqCst)
                    {
                        return;
                    }
                    this.note_terminal().await;
                }
            })
        });
    }

    pub fn reload(self: &Arc<Self>) {
        self.spawn(|this| Box::pin(async move { this.reload_now().await }));
    }

    pub async fn reload_now(self: &Arc<Self>) {
        let directory = lock(&self.state).directory.clone();
        if let Some(directory) = directory {
            self.list(directory).await;
        } else {
            self.open_browser().await;
        }
    }

    /// The first open: where the terminal is working, or home when that
    /// is not known.
    pub async fn open_browser(self: &Arc<Self>) {
        if let Some(directory) = self.surface.working_directory().await {
            lock(&self.state).seen = Some(directory.clone());
            self.list(directory).await;
            return;
        }
        self.home().await;
    }

    /// Follows the shell when its directory changes. A browser the person
    /// moved stays put until that happens.
    pub async fn note_terminal(self: &Arc<Self>) {
        let reported = self.surface.directory();
        let changed = {
            let mut state = lock(&self.state);
            if state.seen == reported {
                return;
            }
            state.seen.clone_from(&reported);
            reported
        };
        if let Some(directory) = changed {
            self.list(directory).await;
        }
    }

    pub fn toggle_hidden(&self) {
        let mut state = lock(&self.state);
        state.hidden = !state.hidden;
        if !state.hidden {
            let visible: HashSet<_> = state.listed().map(|entry| entry.path.as_str()).collect();
            let selection = state.selection.retained(|path| visible.contains(path));
            let clear_preview = state.selection.lead().is_some_and(|path| !visible.contains(path));
            let stop_renaming =
                state.renaming.as_deref().is_some_and(|path| !visible.contains(path));
            state.selection = selection;
            if clear_preview {
                state.preview = None;
                state.preview_generation += 1;
            }
            if stop_renaming {
                state.renaming = None;
            }
        }
        drop(state);
        self.host.refresh();
    }

    pub fn go_up(self: &Arc<Self>) {
        let Some(directory) = lock(&self.state).directory.clone() else { return };
        if directory != "/" {
            let enclosing = parent(&directory);
            // The Windows drive list sits above both drives and UNC shares.
            let share_root = enclosing.strip_prefix("//").is_some_and(|path| !path.contains('/'));
            self.go(if cfg!(windows) && share_root && self.reach().on_this_machine {
                "/".to_owned()
            } else {
                enclosing
            });
        }
    }

    pub fn go_home(self: &Arc<Self>) {
        self.spawn(|this| Box::pin(async move { this.home().await }));
    }

    pub async fn home(self: &Arc<Self>) {
        let Some(files) = self.shelf_or_fail() else { return };
        match files.home().await {
            Ok(path) => self.list(path).await,
            Err(error) => self.fail(&error),
        }
    }

    pub fn new_folder(self: &Arc<Self>) {
        self.spawn(|this| Box::pin(async move { this.create_folder().await }));
    }

    pub async fn create_folder(self: &Arc<Self>) {
        let Some(files) = self.shelf_or_fail() else { return };
        let Some(directory) = lock(&self.state).directory.clone() else { return };
        let path = join(&directory, &self.free_name_in("untitled folder"));
        if let Err(error) = files.make_directory(path.clone()).await {
            self.fail(&error);
            return;
        }
        self.list(directory).await;
        lock(&self.state).selection = Selection::only(&path);
        self.host.refresh();
    }

    /// `name`, or the first numbered one free in the directory as listed.
    pub fn free_name_in(&self, name: &str) -> String {
        let state = lock(&self.state);
        let taken: Vec<&str> = state
            .entries
            .iter()
            .filter(|entry| !state.relative_path(entry).contains('/'))
            .map(|entry| entry.name.as_str())
            .collect();
        free_name(name, &taken)
    }

    pub fn go(self: &Arc<Self>, directory: String) {
        self.spawn(|this| Box::pin(async move { this.list(directory).await }));
    }

    pub fn go_to_terminal(self: &Arc<Self>) {
        self.spawn(|this| Box::pin(async move { this.go_to_terminal_now().await }));
    }

    /// Where the terminal is working, asked of the far side when its shell
    /// does not say.
    pub async fn go_to_terminal_now(self: &Arc<Self>) {
        match self.surface.working_directory().await {
            Some(directory) => {
                self.close_find();
                self.list(directory).await;
            }
            None => self.fail(crate::NO_WORKING_DIRECTORY),
        }
    }

    pub fn go_back(self: &Arc<Self>) {
        let Some(previous) = lock(&self.state).history.pop() else { return };
        self.spawn(|this| Box::pin(async move { this.list_at(previous, false).await }));
    }

    pub async fn list(self: &Arc<Self>, directory: String) {
        self.list_at(directory, true).await;
    }

    /// Lists `directory` and moves there. Where the browser was goes on the
    /// Back stack, unless `remember` is off: going back.
    pub async fn list_at(self: &Arc<Self>, directory: String, remember: bool) {
        let Some(files) = self.shelf_or_fail() else { return };
        let directory = files.browser_path(&directory).unwrap_or(directory);
        let generation = self.begin_listing(&directory);
        self.host.refresh();
        let mut listed = files.list(directory.clone()).await.map(sort_entries);
        // Reload open branches in parent-first order. Navigation starts a fresh tree.
        let branches = {
            let state = lock(&self.state);
            if state.directory.as_ref() == Some(&directory) {
                state.expanded.keys().cloned().collect::<Vec<_>>()
            } else {
                Vec::new()
            }
        };
        let mut branch_error = None;
        let mut refreshed = BTreeMap::new();
        if let Ok(entries) = &mut listed {
            for path in branches {
                let Some(index) =
                    entries.iter().position(|e| e.path == path && e.kind == FileKind::Directory)
                else {
                    continue;
                };
                match files.list(path.clone()).await {
                    Ok(children) => {
                        entries.splice(index + 1..index + 1, sort_entries(children));
                        refreshed.insert(path, 0);
                    }
                    Err(error) => branch_error = Some(error),
                }
                if lock(&self.state).generation != generation {
                    return;
                }
            }
        }
        let mut state = lock(&self.state);
        if state.generation != generation {
            return;
        }
        state.loading = false;
        match listed {
            Ok(entries) => {
                state.selection =
                    state.selection.retained(|path| entries.iter().any(|entry| entry.path == path));
                state.entries = entries;
                state.expanded = refreshed;
                state.problem = branch_error;
            }
            // A directory that would not list again keeps the rows it had.
            Err(error) => {
                if state.directory.as_ref() != Some(&directory) {
                    state.entries.clear();
                    state.expanded.clear();
                }
                state.problem = Some(error);
            }
        }
        if let Some(previous) = state.directory.take().filter(|previous| *previous != directory)
            && remember
        {
            state.history.push(previous);
        }
        state.directory = Some(directory);
        drop(state);
        self.host.refresh();
    }

    pub async fn toggle_folder(self: &Arc<Self>, path: String) {
        let Some(files) = self.shelf_or_fail() else { return };
        let (generation, ticket) = {
            let mut state = lock(&self.state);
            if state.loading
                || !state.entry(&path).is_some_and(|entry| entry.kind == FileKind::Directory)
            {
                return;
            }
            if state.expanded.remove(&path).is_some() {
                let prefix = format!("{path}/");
                state.expanded.retain(|child, _| !child.starts_with(&prefix));
                state.entries.retain(|entry| !entry.path.starts_with(&prefix));
                state.selection = state.selection.retained(|child| !child.starts_with(&prefix));
                drop(state);
                self.host.refresh();
                return;
            }
            state.next_branch += 1;
            let ticket = state.next_branch;
            state.expanded.insert(path.clone(), ticket);
            (state.generation, ticket)
        };
        self.host.refresh();
        let children = files.list(path.clone()).await;
        let mut state = lock(&self.state);
        if state.generation != generation || state.expanded.get(&path) != Some(&ticket) {
            return;
        }
        match children {
            Ok(children) => {
                if let Some(index) = state.entries.iter().position(|entry| entry.path == path) {
                    state.entries.splice(index + 1..index + 1, sort_entries(children));
                }
                state.problem = None;
            }
            Err(error) => {
                state.expanded.remove(&path);
                state.problem = Some(error);
            }
        }
        drop(state);
        self.host.refresh();
    }

    fn begin_listing(&self, directory: &str) -> u64 {
        let mut state = lock(&self.state);
        // The initial listing can start because a link opened the
        // inspector. Keep that preview. A later directory change clears
        // the old selection before loading, so it cannot erase a newer one.
        if state.directory.as_ref().is_some_and(|current| current != directory) {
            state.selection = Selection::default();
            state.preview = None;
            state.renaming = None;
            state.preview_generation += 1;
        }
        state.loading = true;
        state.problem = None;
        state.generation += 1;
        state.generation
    }

    /// The bytes of a short file shown under the list: where no previewer
    /// is, and for a printed path's Quick Look there.
    pub async fn preview_entry(self: &Arc<Self>, entry: FileEntry) {
        let Some(files) = self.shelf() else { return };
        let generation = {
            let mut state = lock(&self.state);
            state.selection = Selection::only(&entry.path);
            state.preview = None;
            state.problem = None;
            state.preview_generation += 1;
            state.preview_generation
        };
        self.host.refresh();
        let preview = if entry.size > PREVIEW_LIMIT {
            Ok(format!("{} bytes", entry.size))
        } else {
            match files.read(entry.path, PREVIEW_LIMIT).await {
                Ok(bytes) => Ok(preview_text(&bytes)),
                Err(error) if error == "too large" => Ok(format!("{} bytes", entry.size)),
                Err(error) => Err(error),
            }
        };
        let mut state = lock(&self.state);
        if state.preview_generation != generation {
            return;
        }
        match preview {
            Ok(text) => state.preview = Some(text),
            Err(error) => state.problem = Some(error),
        }
        drop(state);
        self.host.refresh();
    }

    pub fn connected(&self) -> bool {
        self.shelf().is_some_and(|files| files.connected())
    }

    /// What the browser can do with an entry besides list it.
    pub fn reach(&self) -> Reach {
        self.shelf().map_or_else(Reach::default, |files| Reach {
            editing: files.supports_editing(),
            on_this_machine: files.on_this_machine(),
        })
    }

    /// Shows a file or folder on this machine selected in Finder or File
    /// Explorer. The browser stays as it is.
    pub async fn show_locally(&self, entry: &FileEntry) {
        if !self.host.reveal_file(entry.path.clone()).await {
            self.fail("Could not show it.");
        }
    }

    pub fn perform(
        self: &Arc<Self>,
        id: &str,
        mut pointed: Pointed,
        directory: Option<BoxFuture<Option<String>>>,
    ) {
        let id = id.to_owned();
        self.spawn(|this| {
            Box::pin(async move {
                if let Some(directory) = directory
                    && let Some(found) = directory.await
                {
                    pointed.directory = Some(found);
                }
                this.perform_now(&id, &pointed).await;
            })
        });
    }

    pub async fn perform_now(self: &Arc<Self>, id: &str, pointed: &Pointed) {
        if self.shelf_or_fail().is_none() {
            return;
        }
        // Said where it was pressed: the inspector may not even be open.
        let Some(entry) = self.resolve(pointed).await else {
            self.surface.link_note(crate::NOT_FOUND);
            return;
        };
        // Finder or File Explorer comes forward; the inspector stays as it was.
        if id == crate::SHOW_LOCALLY {
            self.show_locally(&entry).await;
            return;
        }
        self.surface.focus();
        self.surface.show();
        match id {
            "download" => self.download(vec![entry]).await,
            "reveal" => self.reveal(entry).await,
            _ if entry.kind == FileKind::Directory => self.reveal(entry).await,
            // Opened or previewed, the file is shown in its folder too.
            "edit" if entry.kind == FileKind::File => {
                self.reveal(entry.clone()).await;
                self.edit(entry).await;
            }
            _ => {
                self.reveal(entry.clone()).await;
                self.look(entry).await;
            }
        }
    }

    /// Opens a file in this Mac's editor for it; previews it otherwise.
    pub async fn edit(self: &Arc<Self>, entry: FileEntry) {
        let Some(files) = self.shelf_or_fail() else { return };
        match files.edit(entry.path.clone(), crate::prefs::ask_above(&*self.host)).await {
            Ok(true) => {}
            Ok(false) => self.look(entry).await,
            Err(error) => self.fail(&error),
        }
    }

    /// Shows the entry in the browser: its directory, with it selected.
    pub async fn reveal(self: &Arc<Self>, entry: FileEntry) {
        if entry.kind == FileKind::Directory {
            self.list(entry.path).await;
            return;
        }
        self.list(parent(&entry.path)).await;
        let mut state = lock(&self.state);
        if let Some(row) = state.entries.iter().find(|row| row.path == entry.path) {
            state.hidden |= row.hidden || row.name.starts_with('.');
            state.selection = Selection::only(&entry.path);
        }
        drop(state);
        self.host.refresh();
    }

    /// The entry a printed path names: where it says, then beside the paths
    /// printed around it. Only `~`, or a relative path from a terminal
    /// whose directory is not known, is guessed at home.
    pub async fn resolve(&self, pointed: &Pointed) -> Option<FileEntry> {
        let files = self.shelf()?;
        let browser = lock(&self.state).directory.clone();
        let native = files.browser_path(&pointed.path);
        let path = native.as_deref().unwrap_or(&pointed.path);
        let printed: Vec<String> =
            std::iter::once(path.to_owned()).chain(beside(path, &pointed.nearby)).collect();
        let mut tried = Vec::new();
        for printed in &printed {
            let near = candidates(printed, pointed.directory.as_deref(), browser.as_deref(), None);
            for candidate in near {
                if tried.contains(&candidate) {
                    continue;
                }
                if let Ok(entry) = files.stat(candidate.clone()).await {
                    return Some(entry);
                }
                tried.push(candidate);
            }
        }
        let from_home = |printed: &&String| {
            printed.as_str() == "~"
                || printed.starts_with("~/")
                || (!printed.starts_with('/') && pointed.directory.is_none())
        };
        if !printed.iter().any(|printed| from_home(&printed)) {
            return None;
        }
        let home = files.home().await.ok()?;
        for printed in printed.iter().filter(from_home) {
            for candidate in candidates(printed, None, None, Some(&home)) {
                if !tried.contains(&candidate)
                    && let Ok(entry) = files.stat(candidate).await
                {
                    return Some(entry);
                }
            }
        }
        None
    }

    pub fn fail(&self, error: &str) {
        let mut state = lock(&self.state);
        state.loading = false;
        state.problem = Some(error.to_owned());
        drop(state);
        self.host.refresh();
    }
}

fn preview_text(bytes: &[u8]) -> String {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return format!("{} bytes", bytes.len());
    };
    if text.contains('\0') {
        return format!("{} bytes", bytes.len());
    }
    const SHOWN: usize = 32 * 1024;
    // The far side's bytes (`Names.displayText`): lines and tabs stay, and
    // nothing in them can reorder or control what is drawn.
    text.chars()
        .take(SHOWN)
        .filter(|character| !cordis_plugin::text::is_direction_control(*character))
        .map(|character| match character {
            '\n' | '\t' => character,
            _ if character.is_control() => '\u{FFFD}',
            _ => character,
        })
        .collect()
}
