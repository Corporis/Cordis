//! The browser on one terminal: where it is, what that directory holds,
//! and what a printed path resolves to.
//!
//! Listing waits until the inspector is shown. The shell's directory is
//! followed when it changes; a directory the person opened stays until then.

#[cfg(any(test, feature = "gpui"))]
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

#[cfg(any(test, feature = "gpui"))]
use tether_plugin::text;
use tether_plugin::{BoxFuture, FileEntry, FileKind, FileShelf, Host, Pointed, Surface};

#[cfg(any(test, feature = "gpui"))]
use crate::paths::Query;
use crate::paths::{candidates, free_name, join, parent};
use crate::selection::Selection;
use crate::transfers::Transfers;

/// A preview reads this much and then stops. Larger files stay where they are.
pub(crate) const PREVIEW_LIMIT: u64 = 256 * 1024;

/// How often the shell's directory is noticed while the browser is open.
const FOLLOW: Duration = Duration::from_secs(1);

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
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
pub(crate) enum Ask {
    /// Files to send into `directory` on the far side.
    #[cfg(any(test, feature = "gpui"))]
    Upload { directory: String },
    /// A folder to save `entries` into.
    SaveTo { entries: Vec<FileEntry> },
}

/// One row the view paints.
#[cfg(any(test, feature = "gpui"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub path: String,
    pub name: String,
    pub directory: bool,
    pub selected: bool,
}

/// What the view paints. Taken under one lock.
#[cfg(any(test, feature = "gpui"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Face {
    pub directory: Option<String>,
    /// How many rows there are. The view asks for the ones it draws.
    pub count: usize,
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
    pub find_ticket: u64,
    pub asking: bool,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) directory: Option<String>,
    pub(crate) entries: Vec<FileEntry>,
    /// The shell directory last followed. A change is a move.
    seen: Option<String>,
    pub(crate) loading: bool,
    pub(crate) problem: Option<String>,
    pub(crate) hidden: bool,
    pub(crate) selection: Selection,
    /// Where the browser was, latest last (`FilesTab.history`).
    pub(crate) history: Vec<String>,
    pub(crate) preview: Option<String>,
    preview_generation: u64,
    generation: u64,
    /// The row whose name is being edited.
    pub(crate) renaming: Option<String>,
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) query: Option<String>,
    /// Bumped when find opens, so the view puts the keyboard in the field.
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) find_ticket: u64,
    pub(crate) ask: Option<Ask>,
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) dragged: Option<crate::drag::Dragged>,
}

impl State {
    /// The entries on screen: hidden ones only when asked, and while
    /// finding by name, only the names that hold what was typed.
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn listed(&self) -> impl Iterator<Item = &FileEntry> {
        let needle = match self.query.as_deref().and_then(Query::classify) {
            Some(Query::Name(needle)) => Some(needle.to_lowercase()),
            _ => None,
        };
        let hidden = self.hidden || needle.as_deref().is_some_and(|needle| needle.starts_with('.'));
        self.entries.iter().filter(move |entry| {
            (hidden || !entry.name.starts_with('.'))
                && needle
                    .as_deref()
                    .is_none_or(|needle| text::display(&entry.name).to_lowercase().contains(needle))
        })
    }

    #[cfg(any(test, feature = "gpui"))]
    fn rows(&self, range: Range<usize>) -> Vec<Row> {
        self.listed()
            .skip(range.start)
            .take(range.len())
            .map(|entry| Row {
                path: entry.path.clone(),
                name: text::display(&entry.name),
                directory: entry.kind == FileKind::Directory,
                selected: self.selection.contains(&entry.path),
            })
            .collect()
    }

    #[cfg(any(test, feature = "gpui"))]
    fn face(&self) -> Face {
        Face {
            directory: self.directory.clone(),
            count: self.listed().count(),
            loading: self.loading,
            problem: self.problem.clone(),
            hidden: self.hidden,
            can_go_back: !self.history.is_empty(),
            preview: self.preview.clone(),
            editing_problem: None,
            renaming: self.renaming.clone(),
            query: self.query.clone(),
            find_ticket: self.find_ticket,
            asking: self.ask.is_some(),
        }
    }

    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn entry(&self, path: &str) -> Option<FileEntry> {
        self.entries.iter().find(|entry| entry.path == path).cloned()
    }
}

/// The browser. Shared by the attachment, its view, and the work it starts.
pub(crate) struct Inner {
    pub(crate) host: Arc<dyn Host>,
    pub(crate) surface: Arc<dyn Surface>,
    files: Mutex<Option<Arc<dyn FileShelf>>>,
    pub(crate) state: Mutex<State>,
    pub(crate) transfers: Transfers,
    showing: AtomicBool,
    /// Bumped when the inspector closes, so a watch from the last open stops.
    watch: AtomicU64,
}

impl Inner {
    pub(crate) fn new(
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

    pub(crate) fn shelf(&self) -> Option<Arc<dyn FileShelf>> {
        lock(&self.files).clone()
    }

    /// The file session, or the browser says it is not connected.
    pub(crate) fn shelf_or_fail(&self) -> Option<Arc<dyn FileShelf>> {
        let shelf = self.shelf();
        if shelf.is_none() {
            self.fail("Not connected.");
        }
        shelf
    }

    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn face(&self) -> Face {
        let mut face = lock(&self.state).face();
        face.editing_problem = self.shelf().and_then(|files| files.editing_problem());
        face
    }

    /// The rows in `range`, and no others: a long directory costs what is drawn.
    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn rows(&self, range: Range<usize>) -> Vec<Row> {
        lock(&self.state).rows(range)
    }

    pub(crate) fn spawn(self: &Arc<Self>, work: impl FnOnce(Arc<Self>) -> BoxFuture<()>) {
        self.host.spawn(work(Arc::clone(self)));
    }

    pub(crate) fn shown(self: &Arc<Self>, on: bool) {
        self.showing.store(on, Ordering::SeqCst);
        if on {
            self.kick_watch();
            self.reload();
        } else {
            self.watch.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub(crate) fn close(&self) {
        self.showing.store(false, Ordering::SeqCst);
        self.watch.fetch_add(1, Ordering::SeqCst);
        *lock(&self.files) = None;
        self.transfers.stop_all();
        let mut state = lock(&self.state);
        state.generation += 1;
        state.preview_generation += 1;
    }

    pub(crate) fn connection_restored(self: &Arc<Self>) {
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

    pub(crate) fn reload(self: &Arc<Self>) {
        self.spawn(|this| Box::pin(async move { this.reload_now().await }));
    }

    pub(crate) async fn reload_now(self: &Arc<Self>) {
        let directory = lock(&self.state).directory.clone();
        if let Some(directory) = directory {
            self.list(directory).await;
        } else {
            self.open_browser().await;
        }
    }

    /// The first open: the shell's directory, or home when it has not said.
    pub(crate) async fn open_browser(self: &Arc<Self>) {
        if let Some(directory) = self.surface.directory() {
            lock(&self.state).seen = Some(directory.clone());
            self.list(directory).await;
            return;
        }
        self.home().await;
    }

    /// Follows the shell when its directory changes. A browser the person
    /// moved stays put until that happens.
    pub(crate) async fn note_terminal(self: &Arc<Self>) {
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

    pub(crate) fn toggle_hidden(&self) {
        let mut state = lock(&self.state);
        state.hidden = !state.hidden;
        drop(state);
        self.host.refresh();
    }

    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn go_up(self: &Arc<Self>) {
        let Some(directory) = lock(&self.state).directory.clone() else { return };
        if directory != "/" {
            self.go(parent(&directory));
        }
    }

    pub(crate) fn go_home(self: &Arc<Self>) {
        self.spawn(|this| Box::pin(async move { this.home().await }));
    }

    pub(crate) async fn home(self: &Arc<Self>) {
        let Some(files) = self.shelf_or_fail() else { return };
        match files.home().await {
            Ok(path) => self.list(path).await,
            Err(error) => self.fail(&error),
        }
    }

    pub(crate) fn new_folder(self: &Arc<Self>) {
        self.spawn(|this| Box::pin(async move { this.create_folder().await }));
    }

    pub(crate) async fn create_folder(self: &Arc<Self>) {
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
    pub(crate) fn free_name_in(&self, name: &str) -> String {
        let state = lock(&self.state);
        let taken: Vec<&str> = state.entries.iter().map(|entry| entry.name.as_str()).collect();
        free_name(name, &taken)
    }

    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn go(self: &Arc<Self>, directory: String) {
        self.spawn(|this| Box::pin(async move { this.list(directory).await }));
    }

    #[cfg(any(test, feature = "gpui"))]
    pub(crate) fn go_back(self: &Arc<Self>) {
        let Some(previous) = lock(&self.state).history.pop() else { return };
        self.spawn(|this| Box::pin(async move { this.list_at(previous, false).await }));
    }

    pub(crate) async fn list(self: &Arc<Self>, directory: String) {
        self.list_at(directory, true).await;
    }

    /// Lists `directory` and moves there. Where the browser was goes on the
    /// Back stack, unless `remember` is off: going back.
    pub(crate) async fn list_at(self: &Arc<Self>, directory: String, remember: bool) {
        let Some(files) = self.shelf_or_fail() else { return };
        let generation = self.begin_listing(&directory);
        self.host.refresh();
        let listed = files.list(directory.clone()).await;
        let mut state = lock(&self.state);
        if state.generation != generation {
            return;
        }
        state.loading = false;
        match listed {
            Ok(entries) => {
                state.selection =
                    state.selection.retained(|path| entries.iter().any(|entry| entry.path == path));
                state.entries = sort_entries(entries);
                state.problem = None;
            }
            // A directory that would not list again keeps the rows it had.
            Err(error) => {
                if state.directory.as_ref() != Some(&directory) {
                    state.entries.clear();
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
    pub(crate) async fn preview_entry(self: &Arc<Self>, entry: FileEntry) {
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

    pub(crate) fn connected(&self) -> bool {
        self.shelf().is_some_and(|files| files.connected())
    }

    pub(crate) fn supports_editing(&self) -> bool {
        self.shelf().is_some_and(|files| files.supports_editing())
    }

    pub(crate) fn perform(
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

    pub(crate) async fn perform_now(self: &Arc<Self>, id: &str, pointed: &Pointed) {
        let Some(entry) = self.resolve(pointed).await else {
            self.fail("No such file.");
            return;
        };
        self.surface.focus();
        self.surface.show();
        match id {
            "download" => self.download(vec![entry]).await,
            "reveal" => self.reveal(entry).await,
            "edit" if entry.kind == FileKind::File => self.edit(entry).await,
            _ if entry.kind == FileKind::Directory => self.reveal(entry).await,
            _ => self.look(entry).await,
        }
    }

    /// Opens a file in this Mac's editor for it; previews it otherwise.
    pub(crate) async fn edit(self: &Arc<Self>, entry: FileEntry) {
        let Some(files) = self.shelf_or_fail() else { return };
        match files.edit(entry.path.clone(), crate::prefs::ask_above(&*self.host)).await {
            Ok(true) => {}
            Ok(false) => self.look(entry).await,
            Err(error) => self.fail(&error),
        }
    }

    /// Shows the entry in the browser: its directory, with it selected.
    pub(crate) async fn reveal(self: &Arc<Self>, entry: FileEntry) {
        if entry.kind == FileKind::Directory {
            self.list(entry.path).await;
            return;
        }
        self.list(parent(&entry.path)).await;
        lock(&self.state).selection = Selection::only(&entry.path);
        self.host.refresh();
    }

    pub(crate) async fn resolve(&self, pointed: &Pointed) -> Option<FileEntry> {
        let files = self.shelf()?;
        let browser = lock(&self.state).directory.clone();
        let path = &pointed.path;
        let near = candidates(path, pointed.directory.as_deref(), browser.as_deref(), None);
        for candidate in &near {
            if let Ok(entry) = files.stat(candidate.clone()).await {
                return Some(entry);
            }
        }
        if path.starts_with('/') {
            return None;
        }
        let home = files.home().await.ok()?;
        for candidate in candidates(path, None, None, Some(&home)) {
            if !near.contains(&candidate)
                && let Ok(entry) = files.stat(candidate).await
            {
                return Some(entry);
            }
        }
        None
    }

    pub(crate) fn fail(&self, error: &str) {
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
        .filter(|character| !tether_plugin::text::is_direction_control(*character))
        .map(|character| match character {
            '\n' | '\t' => character,
            _ if character.is_control() => '\u{FFFD}',
            _ => character,
        })
        .collect()
}
