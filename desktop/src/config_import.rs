//! This machine's SSH configuration, read into the library: the Mac
//! `ConfigImport` and `HostStore+Import`.
//!
//! The library is the one source of truth; the configuration is where hosts
//! come from. A quiet read (`reconcile`) adds a stanza the library has not
//! seen and lets an edited stanza update its host, and a stanza nobody
//! touched never undoes a change made in Tether. Opening asks before the
//! other read (`import_all`), which copies the file over the hosts it names.
//! Neither writes the file.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{Value, json};

use crate::hosts::Host;
use crate::library::{
    Keychain, Library, name_based_uuid, new_id, pair, pairs, security_digest, set_pair,
    shared_record, swift_date, swift_now, text, validate,
};
use crate::ssh_config::{Entry, SshConfig, abbreviate};

/// What a host is as far as both the file and the library can say it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
    pub name: String,
    pub host_name: String,
    pub user: String,
    pub port: u16,
}

impl Face {
    fn of_entry(entry: &Entry, default_user: &str) -> Self {
        Self {
            name: entry.alias.clone(),
            host_name: entry.host_name.clone(),
            user: entry.user.clone().unwrap_or_else(|| default_user.to_owned()),
            port: entry.port.unwrap_or(22),
        }
    }

    fn of_profile(profile: &Value) -> Self {
        Self {
            name: text(profile, "label"),
            host_name: text(profile, "hostname"),
            user: text(profile, "username"),
            port: profile["port"].as_u64().and_then(|p| u16::try_from(p).ok()).unwrap_or(22),
        }
    }

    fn of_json(value: &Value) -> Option<Self> {
        Some(Self {
            name: value["name"].as_str()?.to_owned(),
            host_name: value["hostName"].as_str()?.to_owned(),
            user: value["user"].as_str()?.to_owned(),
            port: value["port"].as_u64().and_then(|p| u16::try_from(p).ok())?,
        })
    }

    fn json(&self) -> Value {
        json!({"name": self.name, "hostName": self.host_name, "user": self.user, "port": self.port})
    }

    /// The same machine and account, whatever it is called.
    fn same_address(&self, other: &Face) -> bool {
        self.host_name == other.host_name && self.user == other.user && self.port == other.port
    }
}

/// Which library host a stanza became, and what the stanza said when last read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub id: String,
    pub file: String,
    pub seen: Option<Face>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Not in the library yet: add it.
    Add(Entry),
    /// The stanza was edited: its host takes what it says now.
    Take { entry: Entry, id: String, replacing: Option<String> },
    /// Linked; the library's host stands as it is.
    Keep { entry: Entry, id: String },
    /// The link no longer means anything.
    Forget(String),
}

/// What the plan looks at.
pub struct Input<'a> {
    pub entries: &'a [Entry],
    /// Each file's modification time, as a Swift date.
    pub modified: &'a HashMap<String, f64>,
    pub records: &'a [(String, Value)],
    pub links: &'a BTreeMap<String, Link>,
    pub default_user: &'a str,
}

/// `ConfigImport.plan`: pure, from what the file says, what the library
/// says and what the file said last time.
pub fn plan(input: &Input) -> Vec<Step> {
    let record = |id: &str| input.records.iter().find(|(key, _)| key == id).map(|(_, r)| r);
    let deleted = |r: &Value| r["deleted"].as_bool() == Some(true);
    let present: BTreeSet<&String> = input.entries.iter().map(|e| &e.alias).collect();
    let mut claimed: BTreeSet<String> = input.links.values().map(|l| l.id.clone()).collect();
    let mut gone: BTreeMap<String, Link> = input
        .links
        .iter()
        .filter(|(alias, _)| !present.contains(alias))
        .map(|(a, l)| (a.clone(), l.clone()))
        .collect();
    let mut steps = Vec::new();

    for entry in input.entries {
        let face = Face::of_entry(entry, input.default_user);
        if let Some(link) = input.links.get(&entry.alias) {
            let Some(found) = record(&link.id).filter(|r| r["vanished"].as_bool() != Some(true))
            else {
                // Its host went with an iCloud reset: the stanza brings it back.
                steps.push(Step::Forget(entry.alias.clone()));
                claimed.remove(&link.id);
                steps.push(Step::Add(entry.clone()));
                continue;
            };
            if deleted(found) {
                // Deleted in Tether: it stays deleted until the stanza is edited.
                if link.seen.as_ref() != Some(&face) {
                    steps.push(Step::Forget(entry.alias.clone()));
                    steps.push(Step::Add(entry.clone()));
                }
                continue;
            }
            steps.push(decide(entry, &face, found, link.seen.as_ref(), input));
            continue;
        }
        // A name changed in the file: the stanza that left the same file with
        // the same address is this one, renamed.
        let renamed = gone.iter().find(|(_, link)| {
            Some(&link.file) == entry.file.as_ref()
                && record(&link.id).is_some_and(|r| {
                    !deleted(r) && Face::of_profile(&r["profile"]).same_address(&face)
                })
        });
        if let Some((alias, link)) = renamed.map(|(a, l)| (a.clone(), l.clone())) {
            gone.remove(&alias);
            steps.push(Step::Take { entry: entry.clone(), id: link.id, replacing: Some(alias) });
            continue;
        }
        // The same name another device added is the same host.
        let named = input.records.iter().find(|(id, r)| {
            !deleted(r)
                && r["profile"]["label"].as_str() == Some(&entry.alias)
                && !claimed.contains(id)
        });
        if let Some((id, found)) = named {
            claimed.insert(id.clone());
            steps.push(decide(entry, &face, found, None, input));
            continue;
        }
        steps.push(Step::Add(entry.clone()));
    }
    // A stanza taken out of the file takes nothing out of the library.
    steps.extend(gone.into_keys().map(Step::Forget));
    steps
}

/// Only an edited stanza updates its host; when both changed, the later wins.
fn decide(entry: &Entry, face: &Face, record: &Value, seen: Option<&Face>, input: &Input) -> Step {
    let id = text(&record["profile"], "id");
    let library = Face::of_profile(&record["profile"]);
    let keep = Step::Keep { entry: entry.clone(), id: id.clone() };
    let take = Step::Take { entry: entry.clone(), id, replacing: None };
    if library == *face || seen == Some(face) {
        return keep;
    }
    let library_changed = seen.is_none_or(|seen| *seen != library);
    if !library_changed {
        return take;
    }
    let file_time =
        entry.file.as_ref().and_then(|f| input.modified.get(f)).copied().unwrap_or(f64::MIN);
    let library_time = record["profile"]["modified"].as_f64().unwrap_or(f64::MIN);
    if file_time > library_time { take } else { keep }
}

/// The configuration as it is on disk now.
pub enum Read {
    Config(SshConfig),
    /// No file: as though it named nothing.
    Missing,
    /// There, and unreadable: nothing is imported from it.
    Failed(String),
}

impl Read {
    pub fn at(location: &Path) -> Self {
        if !location.exists() {
            return Self::Missing;
        }
        match SshConfig::read(location, &[]) {
            Ok(config) => Self::Config(config),
            Err(error) => Self::Failed(error.to_string()),
        }
    }

    fn config(self) -> Option<SshConfig> {
        match self {
            Self::Config(config) => Some(config),
            Self::Missing => Some(SshConfig::parse("", None, &|_| Vec::new())),
            Self::Failed(_) => None,
        }
    }
}

/// `~/.ssh/config`.
pub fn location() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".ssh").join("config"))
}

/// `NSUserName`: who `ssh` logs in as when a stanza names no `User`.
pub fn default_user() -> String {
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default()
}

/// What an import from the file would change (`ConfigurationImport`).
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    /// The file, with the home directory as `~`. Several: the config that included them.
    pub source: String,
    /// When that file was last written; the newest of several.
    pub modified: Option<SystemTime>,
    /// What Import would write over the library, as a unified diff.
    pub diff: String,
    pub names: Vec<String>,
}

/// A configuration and the library, together: what `HostStore+Import` reads.
pub struct Importer<'a> {
    pub library: &'a mut Library,
    pub keychain: &'a dyn Keychain,
    pub config: SshConfig,
    pub location: PathBuf,
    pub default_user: String,
}

impl<'a> Importer<'a> {
    /// `None` when the file is there and cannot be read.
    pub fn new(
        library: &'a mut Library,
        keychain: &'a dyn Keychain,
        location: &Path,
    ) -> Option<Self> {
        let config = Read::at(location).config()?;
        Some(Self {
            library,
            keychain,
            config,
            location: location.to_path_buf(),
            default_user: default_user(),
        })
    }

    fn location_text(&self) -> String {
        self.location.to_string_lossy().into_owned()
    }

    /// Which library host each stanza became.
    pub fn links(&self) -> BTreeMap<String, Link> {
        let snapshot = self.library.snapshot();
        if let Some(imports) = snapshot["imports"].as_object() {
            return imports
                .iter()
                .filter_map(|(alias, link)| {
                    Some((
                        alias.clone(),
                        Link {
                            id: link["id"].as_str()?.to_owned(),
                            file: text(link, "file"),
                            seen: Face::of_json(&link["seen"]),
                        },
                    ))
                })
                .collect();
        }
        let file = self.location_text();
        snapshot["adoptedAliases"]
            .as_object()
            .map(|aliases| {
                aliases
                    .iter()
                    .filter_map(|(alias, id)| {
                        Some((
                            alias.clone(),
                            Link { id: id.as_str()?.to_owned(), file: file.clone(), seen: None },
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn modified(&self) -> HashMap<String, f64> {
        self.config
            .files()
            .into_iter()
            .filter_map(|file| {
                let time = std::fs::metadata(&file).and_then(|m| m.modified()).ok()?;
                Some((file, swift_date(time)))
            })
            .collect()
    }

    /// What the file says has changed, read into the library. Safe to call
    /// often: when nothing changed it writes nothing.
    pub fn reconcile(&mut self) -> Result<(), String> {
        let entries = self.config.entries();
        let records = pairs(self.library.snapshot(), "records");
        let (links, modified) = (self.links(), self.modified());
        let steps = plan(&Input {
            entries: &entries,
            modified: &modified,
            records: &records,
            links: &links,
            default_user: &self.default_user,
        });
        self.apply(&steps)
    }

    /// Copies the file over the hosts it names. A host the file does not name stays.
    pub fn import_all(&mut self) -> Result<(), String> {
        let mut steps = Vec::new();
        for entry in self.config.entries() {
            match self.matching(&entry) {
                Some(found) if found.deleted || self.differs(&entry, &found.record) => {
                    steps.push(Step::Take { entry, id: found.id, replacing: found.replacing })
                }
                Some(found) => steps.push(Step::Keep { entry, id: found.id }),
                None => steps.push(Step::Add(entry)),
            }
        }
        let reviving: Vec<String> = steps
            .iter()
            .filter_map(|step| {
                let Step::Take { id, .. } = step else { return None };
                let record = self.library.record(id)?;
                let conflicted = record["conflicts"].as_object().is_some_and(|c| !c.is_empty());
                (record["deleted"].as_bool() == Some(true) || conflicted).then(|| id.clone())
            })
            .collect();
        if !reviving.is_empty() {
            self.library.update(self.keychain, false, |state| {
                for id in &reviving {
                    if let Some(mut record) = pair(state, "records", id).cloned() {
                        record["deleted"] = json!(false);
                        record["conflicts"] = json!({});
                        set_pair(state, "records", id, Some(record));
                    }
                }
                Ok(())
            })?;
        }
        self.apply(&steps)
    }

    /// The offer, or nothing when the file and the library already agree.
    /// `when` writes a time as the person reads it.
    pub fn offer(&self, when: &dyn Fn(SystemTime) -> String) -> Option<Offer> {
        let changes: Vec<(Option<String>, String, String)> = self
            .config
            .entries()
            .into_iter()
            .filter_map(|entry| Some((entry.file.clone(), entry.alias.clone(), self.diff(&entry)?)))
            .collect();
        if changes.is_empty() {
            return None;
        }
        let mut files: Vec<String> = Vec::new();
        for file in changes.iter().filter_map(|(file, _, _)| file.clone()) {
            if !files.contains(&file) {
                files.push(file);
            }
        }
        let time = |file: &String| std::fs::metadata(file).and_then(|m| m.modified()).ok();
        let source = if files.len() == 1 { files[0].clone() } else { self.location_text() };
        let body = if files.len() <= 1 {
            changes.iter().map(|(_, _, hunk)| hunk.as_str()).collect::<Vec<_>>().join("\n")
        } else {
            changes
                .iter()
                .map(|(file, _, hunk)| {
                    let path = abbreviate(file.as_deref().unwrap_or(&self.location_text()));
                    let heading = match file.as_ref().and_then(time) {
                        Some(modified) => format!("{path}  {}", when(modified)),
                        None => path,
                    };
                    format!("{heading}\n{hunk}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        Some(Offer {
            source: abbreviate(&source),
            modified: files.iter().filter_map(time).max(),
            diff: body,
            names: changes.into_iter().map(|(_, name, _)| name).collect(),
        })
    }

    /// One host, as a unified diff of the settings Import would copy.
    fn diff(&self, entry: &Entry) -> Option<String> {
        let limits = self.unsupported(entry).unwrap_or_default();
        let Some(found) = self.matching(entry).filter(|m| !m.deleted) else {
            return Some(self.added(entry, &limits));
        };
        let library = Face::of_profile(&found.record["profile"]);
        let file = Face::of_entry(entry, &self.default_user);
        let mut lines = Vec::new();
        if library.name != file.name {
            lines.push(format!("-Host {}", library.name));
            lines.push(format!("+Host {}", file.name));
        } else {
            lines.push(format!(" Host {}", file.name));
        }
        let mut setting = |keyword: &str, old: Option<String>, new: Option<String>| {
            if old == new {
                return;
            }
            if let Some(old) = old.filter(|o| !o.is_empty()) {
                lines.push(format!("-  {keyword} {old}"));
            }
            if let Some(new) = new.filter(|n| !n.is_empty()) {
                lines.push(format!("+  {keyword} {new}"));
            }
        };
        setting("HostName", Some(library.host_name.clone()), Some(file.host_name.clone()));
        setting("User", Some(library.user.clone()), Some(file.user.clone()));
        let port = |p: u16| (p != 22).then(|| p.to_string());
        setting("Port", port(library.port), port(file.port));
        lines.extend(self.key_lines(&found.record, entry));
        let had: BTreeSet<String> = found.record["profile"]["unsupported"]
            .as_array()
            .map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        for token in had.iter().filter(|t| !limits.contains(t)) {
            lines.push(format!("-  {}", shown_keyword(token)));
        }
        for token in limits.iter().filter(|t| !had.contains(*t)) {
            lines.push(format!("+  {}", shown_keyword(token)));
        }
        lines.iter().any(|l| l.starts_with('+') || l.starts_with('-')).then(|| lines.join("\n"))
    }

    /// A host the library does not have, or one it deleted that this file still names.
    fn added(&self, entry: &Entry, limits: &[String]) -> String {
        let face = Face::of_entry(entry, &self.default_user);
        let mut lines = vec![format!("+Host {}", entry.alias)];
        if face.host_name != entry.alias {
            lines.push(format!("+  HostName {}", face.host_name));
        }
        if !face.user.is_empty() {
            lines.push(format!("+  User {}", face.user));
        }
        if face.port != 22 {
            lines.push(format!("+  Port {}", face.port));
        }
        if let Some(path) = &entry.identity_file {
            lines.push(format!("+  IdentityFile {}", abbreviate(path)));
        }
        lines.extend(limits.iter().map(|t| format!("+  {}", shown_keyword(t))));
        lines.join("\n")
    }

    /// IdentityFile lines. A key kept in the keychain is not the file's to
    /// change; `default` is ssh's own key files.
    fn key_lines(&self, record: &Value, entry: &Entry) -> Vec<String> {
        let binding = self.binding_of(record);
        if binding.as_ref().is_some_and(|b| b["secretID"].is_string()) {
            return Vec::new();
        }
        let defaults = binding.as_ref().is_some_and(|b| b["defaultKeys"].as_bool() == Some(true));
        let old = binding.as_ref().and_then(|b| b["keyPath"].as_str().map(abbreviate));
        let new = entry.identity_file.as_deref().map(abbreviate);
        if old == new {
            return if new.is_none() && !defaults {
                vec!["+  IdentityFile default".into()]
            } else {
                Vec::new()
            };
        }
        let mut lines = Vec::new();
        match old {
            Some(old) => lines.push(format!("-  IdentityFile {old}")),
            None if defaults => lines.push("-  IdentityFile default".into()),
            None => {}
        }
        lines.push(format!("+  IdentityFile {}", new.unwrap_or_else(|| "default".into())));
        lines
    }

    fn binding_of(&self, record: &Value) -> Option<Value> {
        let credential = record["profile"]["authentication"]["primary"]["id"].as_str()?;
        pair(self.library.snapshot(), "bindings", credential).cloned()
    }

    /// The library host this stanza already is: the link, a rename in the
    /// same file, or the same name.
    fn matching(&self, entry: &Entry) -> Option<Match> {
        let links = self.links();
        if let Some(link) = links.get(&entry.alias)
            && let Some(record) = self.library.record(&link.id)
        {
            let deleted = record["deleted"].as_bool() == Some(true);
            return Some(Match {
                id: link.id.clone(),
                replacing: None,
                deleted,
                record: record.clone(),
            });
        }
        let face = Face::of_entry(entry, &self.default_user);
        let file = entry.file.clone().unwrap_or_else(|| self.location_text());
        let renamed = links.iter().find_map(|(alias, link)| {
            let record = self.library.record(&link.id)?;
            let fits = *alias != entry.alias
                && link.file == file
                && record["deleted"].as_bool() != Some(true)
                && Face::of_profile(&record["profile"]).same_address(&face);
            fits.then(|| Match {
                id: link.id.clone(),
                replacing: Some(alias.clone()),
                deleted: false,
                record: record.clone(),
            })
        });
        if renamed.is_some() {
            return renamed;
        }
        let mut labeled: Vec<(String, Value)> = pairs(self.library.snapshot(), "records")
            .into_iter()
            .filter(|(_, r)| r["profile"]["label"].as_str() == Some(&entry.alias))
            .collect();
        labeled.sort_by(|a, b| a.0.cmp(&b.0));
        let (id, record) = labeled
            .iter()
            .find(|(_, r)| r["deleted"].as_bool() != Some(true))
            .or_else(|| labeled.first())?
            .clone();
        let deleted = record["deleted"].as_bool() == Some(true);
        Some(Match { id, replacing: None, deleted, record })
    }

    /// Whether copying `entry` over `record` would change what the library says.
    fn differs(&self, entry: &Entry, record: &Value) -> bool {
        let face = Face::of_entry(entry, &self.default_user);
        let unsupported = self.unsupported(entry).map(|u| json!(u));
        if Face::of_profile(&record["profile"]) != face
            || record["profile"].get("unsupported").cloned() != unsupported
        {
            return true;
        }
        let binding = self.binding_of(record);
        if binding.as_ref().is_some_and(|b| b["secretID"].is_string()) {
            return false;
        }
        let key_path = binding.as_ref().and_then(|b| b["keyPath"].as_str());
        match &entry.identity_file {
            Some(path) => key_path != Some(path.as_str()),
            None => {
                !binding.as_ref().is_some_and(|b| b["defaultKeys"].as_bool() == Some(true))
                    || key_path.is_some()
            }
        }
    }

    /// What of an entry's configuration Tether cannot follow.
    fn unsupported(&self, entry: &Entry) -> Option<Vec<String>> {
        let limits = self.config.import_limitations(&entry.alias);
        (!limits.is_empty()).then_some(limits)
    }

    /// `HostStore.importedProfile`: every identifier from the stanza's name,
    /// so two machines adding the same stanza add the same host — unless that
    /// name belonged to a deleted host, whose tombstone it must not reuse.
    fn imported_profile(&self, entry: &Entry) -> Value {
        let named = name_based_uuid(&format!("host:{}", entry.alias));
        let id = if self.library.record(&named).is_none() { named } else { new_id() };
        let identity =
            json!({"id": name_based_uuid(&format!("identity:{id}")), "name": entry.alias});
        let primary = json!({
            "id": name_based_uuid(&format!("credential:{id}")),
            "identityID": identity["id"],
            "purpose": "ssh",
            "portability": "deviceBound",
            "exportable": false,
        });
        json!({
            "id": id,
            "label": entry.alias,
            "hostname": entry.host_name,
            "port": entry.port.unwrap_or(22),
            "username": entry.user.clone().unwrap_or_else(|| self.default_user.clone()),
            "tags": [],
            "jumpHosts": [],
            "authentication": {
                "id": name_based_uuid(&format!("authentication:{id}")),
                "identity": identity,
                "primary": primary,
                "confirmation": "automatic",
                "otpPrompt": "Verification code:",
            },
        })
    }

    /// The password an ssh-config entry had saved, copied to be the host's
    /// too when the host has none yet. Copied, not moved.
    fn carry_password(&self, entry: &Entry, id: &str) -> Result<Option<String>, String> {
        if pair(self.library.snapshot(), "passwordBindings", id).is_some() {
            return Ok(None);
        }
        let Some(password) =
            self.keychain.password(&name_based_uuid(&format!("ssh-config:{}", entry.alias)))?
        else {
            return Ok(None);
        };
        let copy = new_id();
        let address = Host {
            hostname: entry.host_name.clone(),
            username: entry.user.clone().unwrap_or_else(|| self.default_user.clone()),
            port: entry.port.unwrap_or(22),
            ..Host::local()
        }
        .address();
        self.keychain.remember(&copy, &format!("Tether — {address}"), &password)?;
        Ok(Some(copy))
    }

    fn apply(&mut self, steps: &[Step]) -> Result<(), String> {
        // Passwords are copied before the library changes, so a keychain that
        // refuses cannot leave a host pointing at nothing.
        let mut added: HashMap<String, (Value, Option<String>)> = HashMap::new();
        for step in steps {
            if let Step::Add(entry) = step {
                let profile = self.imported_profile(entry);
                let password = self.carry_password(entry, &text(&profile, "id"))?;
                added.insert(entry.alias.clone(), (profile, password));
            }
        }
        let modified = self.modified();
        let when = |entry: &Entry| {
            entry.file.as_ref().and_then(|f| modified.get(f)).copied().unwrap_or_else(swift_now)
        };
        let unsupported: HashMap<String, Option<Vec<String>>> = steps
            .iter()
            .filter_map(step_entry)
            .map(|e| (e.alias.clone(), self.unsupported(e)))
            .collect();
        let mut links = self.links();
        let (default_user, location) = (self.default_user.clone(), self.location_text());
        self.library.update(self.keychain, true, |state| {
            let link = |links: &mut BTreeMap<String, Link>, entry: &Entry, id: &str| {
                let seen = Face::of_entry(entry, &default_user);
                links.insert(
                    entry.alias.clone(),
                    Link {
                        id: id.to_owned(),
                        file: entry.file.clone().unwrap_or_else(|| location.clone()),
                        seen: Some(seen),
                    },
                );
            };
            for step in steps {
                match step {
                    Step::Add(entry) => {
                        let Some((mut profile, password)) = added.get(&entry.alias).cloned() else {
                            continue;
                        };
                        profile["modified"] = json!(when(entry));
                        set_unsupported(&mut profile, &unsupported[&entry.alias]);
                        if validate(&profile).is_err() {
                            continue;
                        }
                        let id = text(&profile, "id");
                        set_pair(state, "records", &id, Some(shared_record(&profile)));
                        // This machine's own configuration vouches for what it says.
                        set_pair(state, "approvals", &id, Some(json!(security_digest(&profile))));
                        if let Some(password) = password {
                            set_pair(state, "passwordBindings", &id, Some(json!(password)));
                        }
                        bind_key(entry, &profile, state);
                        link(&mut links, entry, &id);
                    }
                    Step::Take { entry, id, replacing } => {
                        let Some(mut record) = pair(state, "records", id).cloned() else {
                            continue;
                        };
                        if let Some(replacing) = replacing {
                            links.remove(replacing);
                        }
                        let profile = &mut record["profile"];
                        profile["label"] = json!(entry.alias);
                        profile["hostname"] = json!(entry.host_name);
                        profile["username"] =
                            json!(entry.user.clone().unwrap_or_else(|| default_user.clone()));
                        profile["port"] = json!(entry.port.unwrap_or(22));
                        set_unsupported(profile, &unsupported[&entry.alias]);
                        profile["modified"] = json!(when(entry));
                        if validate(profile).is_err() {
                            continue;
                        }
                        record["dirty"] = json!(true);
                        let profile = record["profile"].clone();
                        set_pair(state, "records", id, Some(record));
                        set_pair(state, "approvals", id, Some(json!(security_digest(&profile))));
                        bind_key(entry, &profile, state);
                        link(&mut links, entry, id);
                    }
                    Step::Keep { entry, id } => {
                        let Some(record) = pair(state, "records", id).cloned() else { continue };
                        bind_key(entry, &record["profile"], state);
                        link(&mut links, entry, id);
                    }
                    Step::Forget(alias) => {
                        links.remove(alias);
                    }
                }
            }
            state["imports"] = links
                .iter()
                .map(|(alias, l)| {
                    let mut value = json!({"id": l.id, "file": l.file});
                    if let Some(seen) = &l.seen {
                        value["seen"] = seen.json();
                    }
                    (alias.clone(), value)
                })
                .collect::<serde_json::Map<_, _>>()
                .into();
            state["adoptedAliases"] = json!({});
            Ok(())
        })
    }
}

struct Match {
    id: String,
    replacing: Option<String>,
    deleted: bool,
    record: Value,
}

fn step_entry(step: &Step) -> Option<&Entry> {
    match step {
        Step::Add(entry) | Step::Take { entry, .. } | Step::Keep { entry, .. } => Some(entry),
        Step::Forget(_) => None,
    }
}

fn set_unsupported(profile: &mut Value, unsupported: &Option<Vec<String>>) {
    match unsupported {
        Some(list) => profile["unsupported"] = json!(list),
        None => {
            if let Some(map) = profile.as_object_mut() {
                map.remove("unsupported");
            }
        }
    }
}

/// This machine's key for a host, as its configuration names it — unless a
/// key was chosen in Tether, which the configuration has no say over.
fn bind_key(entry: &Entry, profile: &Value, state: &mut Value) {
    let Some(credential) = profile["authentication"]["primary"]["id"].as_str() else { return };
    if pair(state, "bindings", credential).is_some_and(|b| b["secretID"].is_string()) {
        return;
    }
    let binding = match &entry.identity_file {
        Some(path) => json!({"credentialID": credential, "keyPath": path}),
        None => json!({"credentialID": credential, "defaultKeys": true}),
    };
    set_pair(state, "bindings", credential, Some(binding));
}

fn shown_keyword(token: &str) -> &str {
    match token {
        "proxyjump" => "ProxyJump",
        "proxycommand" => "ProxyCommand",
        "hostkeyalias" => "HostKeyAlias",
        "canonicalizehostname" => "CanonicalizeHostname",
        "remotecommand" => "RemoteCommand",
        "sessiontype" => "SessionType",
        "match" => "Match",
        other => other,
    }
}

/// `formatted(date: .abbreviated, time: .shortened)`, in this machine's time.
pub fn when(time: SystemTime) -> String {
    let local: chrono::DateTime<chrono::Local> = time.into();
    local.format("%b %-d, %Y at %-I:%M %p").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::{Memory, scratch};

    const CONFIG: &str = "/Users/ada/.ssh/config";

    fn entry(alias: &str, host: &str) -> Entry {
        Entry {
            alias: alias.into(),
            host_name: host.into(),
            user: Some("ada".into()),
            port: None,
            identity_file: None,
            file: Some(CONFIG.into()),
        }
    }

    fn record(label: &str, host: &str, modified: Option<f64>, deleted: bool) -> (String, Value) {
        let id = new_id();
        let mut profile = crate::library::new_profile(&id, label, host, "ada", 22, false);
        match modified {
            Some(m) => profile["modified"] = json!(m),
            None => {
                profile.as_object_mut().unwrap().remove("modified");
            }
        }
        let mut record = shared_record(&profile);
        record["deleted"] = json!(deleted);
        (id, record)
    }

    fn face(host: &str) -> Face {
        Face { name: "lab".into(), host_name: host.into(), user: "ada".into(), port: 22 }
    }

    fn link(record: &(String, Value), seen: Option<Face>) -> BTreeMap<String, Link> {
        BTreeMap::from([("lab".into(), Link { id: record.0.clone(), file: CONFIG.into(), seen })])
    }

    fn plan_of(
        entries: &[Entry],
        records: &[(String, Value)],
        links: &BTreeMap<String, Link>,
        modified: Option<f64>,
    ) -> Vec<Step> {
        let modified: HashMap<String, f64> =
            modified.map(|m| HashMap::from([(CONFIG.to_owned(), m)])).unwrap_or_default();
        plan(&Input { entries, modified: &modified, records, links, default_user: "ada" })
    }

    #[test]
    fn both_changed_the_one_changed_last_wins() {
        let now = 800_000_000.0;
        let older = record("lab", "10.0.0.9", Some(now - 60.0), false);
        let lab = entry("lab", "10.0.0.4");
        let steps = plan_of(
            std::slice::from_ref(&lab),
            std::slice::from_ref(&older),
            &link(&older, Some(face("10.0.0.1"))),
            Some(now),
        );
        assert_eq!(
            steps,
            [Step::Take { entry: lab.clone(), id: older.0.clone(), replacing: None }]
        );
        let newer = record("lab", "10.0.0.9", Some(now), false);
        let steps = plan_of(
            std::slice::from_ref(&lab),
            std::slice::from_ref(&newer),
            &link(&newer, Some(face("10.0.0.1"))),
            Some(now - 60.0),
        );
        assert_eq!(steps, [Step::Keep { entry: lab, id: newer.0 }]);
    }

    #[test]
    fn a_host_deleted_in_tether_is_not_brought_back_by_its_stanza() {
        let gone = record("lab", "10.0.0.4", None, true);
        let lab = entry("lab", "10.0.0.4");
        assert!(
            plan_of(
                &[lab],
                std::slice::from_ref(&gone),
                &link(&gone, Some(face("10.0.0.4"))),
                None
            )
            .is_empty()
        );
        let edited = entry("lab", "10.0.0.9");
        let steps = plan_of(
            std::slice::from_ref(&edited),
            std::slice::from_ref(&gone),
            &link(&gone, Some(face("10.0.0.4"))),
            None,
        );
        assert_eq!(steps, [Step::Forget("lab".into()), Step::Add(edited)]);
    }

    #[test]
    fn a_host_icloud_removed_comes_back_from_the_file() {
        let mut gone = record("lab", "10.0.0.4", None, true);
        gone.1["vanished"] = json!(true);
        let lab = entry("lab", "10.0.0.4");
        let steps = plan_of(
            std::slice::from_ref(&lab),
            std::slice::from_ref(&gone),
            &link(&gone, Some(face("10.0.0.4"))),
            None,
        );
        assert_eq!(steps, [Step::Forget("lab".into()), Step::Add(lab)]);
    }

    #[test]
    fn a_stanza_taken_out_takes_nothing_out_and_a_rename_is_followed() {
        let lab = record("lab", "10.0.0.4", None, false);
        let renamed = entry("bench", "10.0.0.4");
        let steps = plan_of(
            std::slice::from_ref(&renamed),
            std::slice::from_ref(&lab),
            &link(&lab, Some(face("10.0.0.4"))),
            None,
        );
        assert_eq!(
            steps,
            [Step::Take { entry: renamed, id: lab.0.clone(), replacing: Some("lab".into()) }]
        );
        let steps =
            plan_of(&[], std::slice::from_ref(&lab), &link(&lab, Some(face("10.0.0.4"))), None);
        assert_eq!(steps, [Step::Forget("lab".into())]);
    }

    fn importer_with<'a>(
        library: &'a mut Library,
        keychain: &'a Memory,
        dir: &Path,
        text: &str,
    ) -> Importer<'a> {
        let location = dir.join("config");
        std::fs::write(&location, text).unwrap();
        let mut importer = Importer::new(library, keychain, &location).unwrap();
        importer.default_user = "ada".into();
        importer
    }

    #[test]
    fn a_quiet_read_adds_new_stanzas_with_their_keys_and_carried_passwords() {
        let path = scratch("import-add");
        let keychain = Memory::default();
        keychain.passwords.borrow_mut().insert(name_based_uuid("ssh-config:lab"), "pw".into());
        let mut library = Library::open(&path).unwrap();
        let dir = path.parent().unwrap().to_path_buf();
        let mut importer = importer_with(
            &mut library,
            &keychain,
            &dir,
            "Host lab\n  HostName 10.0.0.4\n  IdentityFile ~/.ssh/id_lab\nHost inside\n  HostName 10.0.0.9\n  ProxyJump lab\n",
        );
        importer.reconcile().unwrap();
        let hosts = library.hosts();
        let lab = hosts.iter().find(|h| h.label == "lab").unwrap();
        assert_eq!(lab.id, name_based_uuid("host:lab"));
        assert_eq!(lab.key_path.as_deref(), Some("~/.ssh/id_lab"));
        assert_eq!(keychain.password(&lab.password_id).unwrap().as_deref(), Some("pw"));
        let inside = library.record(&name_based_uuid("host:inside")).unwrap();
        assert_eq!(inside["profile"]["unsupported"], json!(["proxyjump"]));
        assert!(library.snapshot()["imports"]["lab"]["seen"].is_object());
        // Read again, nothing changed: the same library.
        let before = library.snapshot().clone();
        importer_with(&mut library, &keychain, &dir, "Host lab\n  HostName 10.0.0.4\n  IdentityFile ~/.ssh/id_lab\nHost inside\n  HostName 10.0.0.9\n  ProxyJump lab\n")
            .reconcile()
            .unwrap();
        assert_eq!(library.snapshot(), &before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_offer_is_a_diff_and_import_copies_the_file_over_its_hosts() {
        let path = scratch("import-offer");
        let keychain = Memory::default();
        let mut library = Library::open(&path).unwrap();
        let dir = path.parent().unwrap().to_path_buf();
        importer_with(&mut library, &keychain, &dir, "Host lab\n  HostName 10.0.0.4\n")
            .reconcile()
            .unwrap();
        // Changed in Tether since; the file is not edited, so a quiet read keeps Tether's.
        let id = name_based_uuid("host:lab");
        library
            .update(&keychain, false, |state| {
                let mut record = pair(state, "records", &id).cloned().unwrap();
                record["profile"]["hostname"] = json!("10.0.0.5");
                set_pair(state, "records", &id, Some(record));
                Ok(())
            })
            .unwrap();
        let mut importer =
            importer_with(&mut library, &keychain, &dir, "Host lab\n  HostName 10.0.0.4\n");
        importer.reconcile().unwrap();
        let offer = importer.offer(&|_| "then".into()).unwrap();
        assert_eq!(offer.names, ["lab"]);
        assert_eq!(offer.diff, " Host lab\n-  HostName 10.0.0.5\n+  HostName 10.0.0.4");
        importer.import_all().unwrap();
        assert!(importer.offer(&|_| "then".into()).is_none());
        assert_eq!(library.record(&id).unwrap()["profile"]["hostname"], json!("10.0.0.4"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
