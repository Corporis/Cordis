//! Durable working copies for a Mac editor, over the same file connection as
//! the browser. A host owns one writer, regardless of how many tabs it has.

mod conflict;
mod install;
mod legacy;
mod record;
mod remote;
mod roots;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::json;
use tether_core::RemoteFiles;
use tether_core::files::{Entry as FileEntry, Kind as FileKind};
use tether_desktop_core::dialog::{Dialog, Role};
use tether_desktop_core::history::Target;
use tether_desktop_core::hosts::LOCAL_ID;
use tether_desktop_core::split::PaneId;
use tether_desktop_core::sync::lock;
use tokio::runtime::Handle;
use uuid::Uuid;

use self::conflict::{conflict_dialog, settle};
use self::legacy::recover_legacy;
use self::record::{
    Aside, Content, EditorApplication, LocalVersion, Record, RemoteVersion, private_dir,
};
use self::remote::{cleanup, download, holds_synced, publish, pull, version};
use self::roots::{drop_aside, forget, holds_unsent, records_in, remove_copy, roots};
pub(crate) use self::roots::{editing_bytes, editing_location, stranded_edits};
use crate::files_shelf::{FileConnection, download_name};
use crate::plugin_host::{EditAction, EditUi};

const RECORD: &str = ".tether-edit.json";
/// What the copy held when a pull last wrote into it, in the copy's folder.
const SET_ASIDE: &str = ".tether-set-aside";
/// How much of a copy is read, then written over, at a time.
const CHUNK: usize = 1 << 20;
const POLL: Duration = Duration::from_secs(2);
/// The longest wait before something that keeps failing is tried again.
const RETRY_LIMIT: Duration = Duration::from_secs(5 * 60);
/// How long an editor that could not be told is given before it counts as gone.
const EDITOR_GRACE: Duration = Duration::from_secs(60);
/// How many file channels in a row may be refused before the refusal is
/// shown: one is a connection settling; several is a host that will not.
const REFUSALS_SHOWN: u32 = 3;
type Conflict = (LocalVersion, Option<RemoteVersion>, Option<Uuid>);
type Deferred = HashMap<PathBuf, Conflict>;

/// One writer for each host, whichever of its profiles asks.
static EDITORS: Mutex<BTreeMap<PathBuf, Weak<Editor>>> = Mutex::new(BTreeMap::new());

/// What one watch remembers between two looks at a host's copies.
#[derive(Default)]
struct Held {
    /// Conflicts the person put off, until either side moves again.
    deferred: Deferred,
    /// What failed, and when it is tried again.
    retries: HashMap<PathBuf, Retry>,
    /// Copies that were not there at the last look.
    missing: HashSet<PathBuf>,
}

/// A failure waited out: tried again when its time comes, and at once when
/// the copy or the far side's file is no longer the one that failed.
struct Retry {
    stamp: LocalVersion,
    /// `None` when the far side could not be asked.
    remote: Option<Option<RemoteVersion>>,
    failures: u32,
    until: Instant,
    error: String,
}

impl Held {
    fn failed(
        &mut self,
        directory: &Path,
        stamp: LocalVersion,
        remote: Option<Option<RemoteVersion>>,
        error: &str,
    ) {
        let failures = self
            .retries
            .get(directory)
            .filter(|retry| retry.stamp == stamp && retry.remote == remote)
            .map_or(0, |retry| retry.failures)
            + 1;
        self.retries.insert(
            directory.to_owned(),
            Retry {
                stamp,
                remote,
                failures,
                until: Instant::now() + retry_delay(failures),
                error: error.to_owned(),
            },
        );
    }

    fn forget(&mut self, directory: &Path) {
        self.deferred.remove(directory);
        self.retries.remove(directory);
        self.missing.remove(directory);
    }
}

/// The poll's own pace after one failure, then twice as long each time.
fn retry_delay(failures: u32) -> Duration {
    POLL.saturating_mul(2u32.saturating_pow(failures.saturating_sub(1))).min(RETRY_LIMIT)
}

pub(crate) struct Editor {
    root: PathBuf,
    /// Roots an earlier build named for a host's whole profile. A change of
    /// port or user gave the host another, and their copies are still its own.
    older: Mutex<Vec<PathBuf>>,
    legacy_root: Option<PathBuf>,
    local: bool,
    label: String,
    ui: EditUi,
    runtime: Handle,
    connections: Mutex<Connections>,
    problem: Mutex<Option<String>>,
    /// Serializes changes to this host's records and the versions they name.
    changes: tokio::sync::Mutex<()>,
    /// Ends the wait between two looks: a session arrived, or a file was opened.
    wake: tokio::sync::Notify,
}

#[derive(Default)]
struct Connections {
    sources: BTreeMap<PaneId, FileConnection>,
    watching: bool,
}

impl Editor {
    pub(crate) fn new(
        target: &Target,
        label: String,
        ui: EditUi,
        runtime: Handle,
    ) -> Option<Arc<Self>> {
        let support = tether_desktop_core::storage::support_dir()?;
        let (root, older) = roots(&support, target)?;
        let mut editors = lock(&EDITORS);
        editors.retain(|_, editor| editor.strong_count() > 0);
        if let Some(editor) = editors.get(&root).and_then(Weak::upgrade) {
            let mut known = editor.older.lock().unwrap();
            if !known.contains(&older) {
                known.push(older);
            }
            drop(known);
            return Some(editor);
        }
        let legacy_root = Uuid::parse_str(&target.host)
            .ok()
            .map(|host| support.join("Editing").join(host.to_string().to_ascii_uppercase()));
        let editor = Arc::new(Self {
            root: root.clone(),
            older: Mutex::new(vec![older]),
            legacy_root,
            local: target.host == LOCAL_ID,
            label,
            ui,
            runtime,
            connections: Mutex::default(),
            problem: Mutex::default(),
            changes: tokio::sync::Mutex::new(()),
            wake: tokio::sync::Notify::new(),
        });
        editors.insert(root, Arc::downgrade(&editor));
        Some(editor)
    }

    /// The host's own root first: that is where a new copy goes.
    fn roots(&self) -> Vec<PathBuf> {
        std::iter::once(self.root.clone()).chain(self.older.lock().unwrap().clone()).collect()
    }

    pub(crate) fn bind(self: &Arc<Self>, pane: PaneId, connection: FileConnection) {
        if self.local {
            return;
        }
        let mut connections = self.connections.lock().unwrap();
        connections.sources.retain(|_, source| !source.closed());
        connections.sources.insert(pane, connection);
        drop(connections);
        self.watch();
        // A session that arrived is a reason to try at once what was waiting.
        self.wake.notify_one();
    }

    /// Opens the far side's `path` in its editor here. A copy that has to
    /// be downloaded and is larger than `ask_above` bytes is asked about.
    pub(crate) async fn edit(
        self: &Arc<Self>,
        files: Arc<RemoteFiles>,
        path: String,
        ask_above: u64,
    ) -> Result<bool, String> {
        let path = files.resolve(&path).await.map_err(describe)?;
        let entry = files.stat(&path).await.map_err(describe)?;
        if entry.kind != FileKind::File || entry.permissions & 0o111 != 0 {
            return Ok(false);
        }
        let name = download_name(&entry.path);
        if self
            .ui
            .request(EditAction::Apple(json!({"action": "canEditDocument", "name": name})))
            .await
            .and_then(|value| value.as_bool())
            != Some(true)
        {
            return Ok(false);
        }
        if self.local {
            self.open(Path::new(&entry.path)).await?;
            return Ok(true);
        }
        if entry.modified.is_none() {
            return Err("The server did not report a modification time for this file.".into());
        }
        {
            let _changes = self.changes.lock().await;
            if let Some(problem) = self.recover_legacy().await {
                self.set_problem(Some(problem));
            }
            let (directory, mut record) = match self.kept(&entry.path)? {
                Some((directory, mut record)) => {
                    self.refresh_kept(&files, &directory, &mut record).await?;
                    (directory, record)
                }
                None => match self.download_copy(&files, entry, name, ask_above).await? {
                    Some(downloaded) => downloaded,
                    None => return Ok(false),
                },
            };
            self.open_copy(&directory, &mut record).await?;
        }
        self.watch();
        self.wake.notify_one();
        Ok(true)
    }

    /// A kept copy, checked against the far side before it is shown again:
    /// a file replaced there under the same name is pulled into a copy that
    /// holds nothing unsent, and asked about in one that holds an edit.
    async fn refresh_kept(
        &self,
        files: &RemoteFiles,
        directory: &Path,
        record: &mut Record,
    ) -> Result<(), String> {
        let stamp = LocalVersion::read(&record.copy(directory)).map_err(describe)?;
        let Some(current) = version(files, &record.path).await? else { return Ok(()) };
        if holds_synced(files, directory, record, current).await? {
            return Ok(());
        }
        record.far_side_replaced();
        self.step(files, directory, record, &mut Deferred::new(), stamp, Some(current)).await
    }

    /// The copy already kept for the far side's `path`.
    fn kept(&self, path: &str) -> Result<Option<(PathBuf, Record)>, String> {
        let Some((directory, record)) =
            self.records().into_iter().find(|(_, record)| record.path == path)
        else {
            return Ok(None);
        };
        match LocalVersion::read(&record.copy(&directory)) {
            Ok(_) => Ok(Some((directory, record))),
            // Nothing of that copy is left to keep. The file is fetched again.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                forget(&directory, &record);
                Ok(None)
            }
            Err(error) => Err(describe(error)),
        }
    }

    /// A new copy of `entry` in a folder of its own, asked about first when
    /// it is larger than `ask_above`. `None` when the person would not.
    async fn download_copy(
        &self,
        files: &RemoteFiles,
        entry: FileEntry,
        name: String,
        ask_above: u64,
    ) -> Result<Option<(PathBuf, Record)>, String> {
        if entry.size > ask_above && !self.allows_download(entry.size).await {
            return Ok(None);
        }
        let directory = self.root.join(Uuid::new_v4().to_string());
        private_dir(&directory).map_err(describe)?;
        let local = directory.join(&name);
        let remote = RemoteVersion::from(&entry);
        let result = async {
            download(files, &entry.path, &local, remote).await?;
            let content =
                File::open(&local).and_then(|mut copy| Content::of(&mut copy)).map_err(describe)?;
            let stamp = LocalVersion::read(&local).map_err(describe)?;
            let record = Record::new(entry.path, name, stamp, remote, Some(content.hash));
            record.save(&directory).map_err(describe)?;
            Ok::<_, String>(record)
        }
        .await;
        match result {
            Ok(record) => Ok(Some((directory, record))),
            Err(error) => {
                let _ = fs::remove_dir_all(directory);
                Err(error)
            }
        }
    }

    /// `Download 52 MB?`: a title and a verb.
    async fn allows_download(&self, size: u64) -> bool {
        let title = format!("Download {}?", tether_plugin::text::byte_count(size));
        let dialog = Dialog::confirm(title, None, "Download", Role::Confirm, Vec::new());
        self.ui.request(EditAction::Ask(dialog)).await.and_then(|value| value.as_u64()) == Some(1)
    }

    /// Opens the copy in its editor, and remembers which one and that it
    /// was opened just now.
    async fn open_copy(&self, directory: &Path, record: &mut Record) -> Result<(), String> {
        let editor = self.open(&record.copy(directory)).await?;
        record.editor = editor.map(|bundle| EditorApplication { bundle, seen: false });
        record.opened = Some(Uuid::new_v4());
        record.save(directory).map_err(describe)
    }

    async fn open(&self, path: &Path) -> Result<Option<String>, String> {
        let response = self
            .ui
            .request(EditAction::Apple(json!({"action": "openEditDocument", "path": path})))
            .await
            .filter(|value| value["opened"] == true)
            .ok_or("The default editor could not open the document.")?;
        Ok(response["editor"].as_str().map(str::to_owned))
    }

    fn records(&self) -> Vec<(PathBuf, Record)> {
        self.roots().iter().flat_map(|root| records_in(root)).collect()
    }

    fn watch(self: &Arc<Self>) {
        let mut connections = self.connections.lock().unwrap();
        if connections.watching
            || (!self.roots().iter().any(|root| root.is_dir())
                && !self.legacy_root.as_ref().is_some_and(|root| root.is_dir()))
        {
            return;
        }
        connections.watching = true;
        let editor = self.clone();
        self.runtime.spawn(async move { editor.run().await });
    }

    async fn run(self: Arc<Self>) {
        let mut held = Held::default();
        // How many times in a row the file channel would not open.
        let mut refused = 0;
        let recovery_problem = {
            let _changes = self.changes.lock().await;
            self.recover_legacy().await
        };
        loop {
            let (source, tabs) = {
                let mut connections = self.connections.lock().unwrap();
                connections.sources.retain(|_, source| !source.closed());
                let source =
                    connections.sources.values().find(|source| source.connected()).cloned();
                if source.is_none() {
                    connections.watching = false;
                }
                (source, connections.sources.len())
            };
            let Some(source) = source else {
                if tabs == 0 {
                    self.release().await;
                }
                if self.records().iter().any(|(directory, record)| holds_unsent(directory, record))
                {
                    self.set_problem(Some("Editing changes are waiting for a connection.".into()));
                } else {
                    self.set_problem(recovery_problem);
                }
                return;
            };
            // With nothing to watch, no file channel is opened to watch it.
            if self.idle(&recovery_problem).await {
                return;
            }
            let mut pause = POLL;
            match source.files().await {
                Ok(files) => {
                    refused = 0;
                    if !self.look(&source, &files, &mut held, &recovery_problem).await {
                        return;
                    }
                }
                Err(error) => {
                    refused += 1;
                    pause = retry_delay(refused);
                    if refused >= REFUSALS_SHOWN {
                        self.set_problem(Some(format!("Edited files cannot be synced. {error}")));
                    }
                }
            }
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                () = self.wake.notified() => {
                    held.retries.clear();
                    refused = 0;
                }
            }
        }
    }

    /// Ends the watch when the host has no copy left. Asked under the lock
    /// an open takes, so a copy made meanwhile starts the watch again.
    async fn idle(&self, recovery_problem: &Option<String>) -> bool {
        let _changes = self.changes.lock().await;
        if !self.records().is_empty() {
            return false;
        }
        self.connections.lock().unwrap().watching = false;
        self.set_problem(recovery_problem.clone());
        true
    }

    /// One look at every copy. `false` when there is none left to look at.
    async fn look(
        &self,
        source: &FileConnection,
        files: &Arc<RemoteFiles>,
        held: &mut Held,
        recovery_problem: &Option<String>,
    ) -> bool {
        let _changes = self.changes.lock().await;
        let records = self.records();
        if records.is_empty() {
            self.connections.lock().unwrap().watching = false;
            self.set_problem(recovery_problem.clone());
            return false;
        }
        let applications = if records.iter().any(|(_, record)| record.editor.is_some()) {
            self.ui
                .request(EditAction::Apple(json!({"action": "editApplications"})))
                .await
                .and_then(|value| serde_json::from_value::<Vec<String>>(value).ok())
        } else {
            None
        };
        let mut problem = recovery_problem.clone();
        let mut failed = false;
        for (directory, mut record) in records {
            match self.sync(files, &directory, &mut record, held).await {
                Err(error) => {
                    failed = true;
                    problem = Some(format!("Could not sync “{}”. {error}", record.name));
                }
                Ok(false) => {}
                Ok(true) if held.deferred.contains_key(&directory) => {
                    problem.get_or_insert_with(|| {
                        format!("“{}” has changes waiting to be resolved.", record.name)
                    });
                }
                Ok(true) => {
                    if let Some(applications) = &applications
                        && let Err(error) =
                            cleanup(files, &directory, &mut record, applications).await
                    {
                        problem = Some(format!("Could not close “{}”. {error}", record.name));
                    }
                }
            }
        }
        // A channel that has ended is not the one the next look uses.
        if failed && let Err(error) = files.home().await {
            source.lost(files, &error);
        }
        self.set_problem(problem);
        true
    }

    /// No terminal on the host is left. A copy whose editor could not be
    /// told goes now, when nothing in it is unsent and it was not opened
    /// just now; one whose editor is known goes when that app quits.
    async fn release(&self) {
        let _changes = self.changes.lock().await;
        for (directory, record) in self.records() {
            let rested = fs::metadata(directory.join(RECORD))
                .and_then(|record| record.modified())
                .is_ok_and(|saved| saved.elapsed().is_ok_and(|age| age >= EDITOR_GRACE));
            if record.editor.is_none()
                && rested
                && !holds_unsent(&directory, &record)
                && let Err(error) = remove_copy(&directory, &record)
            {
                eprintln!("tether-desktop: edit copies: {error}");
            }
        }
    }

    async fn recover_legacy(&self) -> Option<String> {
        let root = self.legacy_root.clone()?;
        let roots = self.roots();
        match tokio::task::spawn_blocking(move || recover_legacy(&root, &roots)).await {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(format!("Could not recover an older editing copy. {error}")),
            Err(error) => Some(format!("Could not recover older editing copies. {error}")),
        }
    }

    /// Brings one copy and its file into step. `false` when the copy is not
    /// there to be looked at.
    async fn sync(
        &self,
        files: &RemoteFiles,
        directory: &Path,
        record: &mut Record,
        held: &mut Held,
    ) -> Result<bool, String> {
        let stamp = match LocalVersion::read(&record.copy(directory)) {
            Ok(stamp) => stamp,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // An editor that saves by removing and writing again is
                // between the two for a moment. Gone at two looks is gone.
                if held.missing.insert(directory.to_owned()) {
                    return Ok(false);
                }
                held.forget(directory);
                forget(directory, record);
                return Ok(false);
            }
            Err(error) => return Err(describe(error)),
        };
        held.missing.remove(directory);
        let waiting = held
            .retries
            .get(directory)
            .filter(|retry| retry.stamp == stamp && Instant::now() < retry.until);
        if let Some(retry) = waiting
            && retry.remote.is_none()
        {
            return Err(retry.error.clone());
        }
        let current = version(files, &record.path).await;
        if let (Some(retry), Ok(current)) = (waiting, &current)
            && retry.remote == Some(*current)
        {
            return Err(retry.error.clone());
        }
        let before = (record.local, record.aside);
        let result = match &current {
            Ok(current) => {
                self.step(files, directory, record, &mut held.deferred, stamp, *current).await
            }
            Err(error) => Err(error.clone()),
        };
        match &result {
            Ok(()) => _ = held.retries.remove(directory),
            Err(error) => held.failed(directory, stamp, current.ok(), error),
        }
        // A clean pull's set-aside bytes go at the next sync that leaves the
        // copy as that pull did: not the one that wrote it.
        if result.is_ok() && before == (record.local, Some(Aside::Pending)) {
            drop_aside(directory, record)?;
        }
        result.map(|()| true)
    }

    async fn step(
        &self,
        files: &RemoteFiles,
        directory: &Path,
        record: &mut Record,
        deferred: &mut Deferred,
        stamp: LocalVersion,
        current: Option<RemoteVersion>,
    ) -> Result<(), String> {
        // Bytes a pull wrote over are asked about before anything else moves.
        let offered = record.aside == Some(Aside::Offered);
        let edited = record.edited || stamp != record.local;
        if !offered && !record.legacy && current == Some(record.remote) {
            deferred.remove(directory);
            if edited {
                return publish(files, directory, record, stamp, record.remote).await;
            }
            return Ok(());
        }
        if !offered && !record.legacy && !edited {
            deferred.remove(directory);
            let Some(current) = current else { return Ok(()) };
            let expected = record.content();
            if pull(files, directory, record, stamp, current, expected).await? {
                return Ok(());
            }
            // The copy holds what its stamp did not show: both sides changed.
        }

        let conflict = (stamp, current, record.opened);
        if deferred.get(directory) == Some(&conflict) {
            return Ok(());
        }
        deferred.remove(directory);
        let reply = self
            .ui
            .request(EditAction::Ask(conflict_dialog(record, &self.label, current.is_some())))
            .await
            .and_then(|value| value.as_u64());
        settle(files, directory, record, deferred, conflict, reply).await
    }

    pub(crate) fn problem(&self) -> Option<String> {
        self.problem.lock().unwrap().clone()
    }

    fn set_problem(&self, value: Option<String>) {
        let mut problem = self.problem.lock().unwrap();
        if *problem != value {
            *problem = value;
            drop(problem);
            self.ui.refresh();
        }
    }
}

fn describe(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn a_failure_waits_twice_as_long_each_time_and_never_past_the_limit() {
        assert_eq!(retry_delay(1), POLL);
        assert_eq!(retry_delay(2), POLL * 2);
        assert_eq!(retry_delay(4), POLL * 8);
        assert_eq!(retry_delay(20), RETRY_LIMIT);
        assert_eq!(retry_delay(u32::MAX), RETRY_LIMIT);
    }
}
