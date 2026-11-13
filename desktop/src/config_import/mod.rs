//! This machine's SSH configuration, read into the library: the Mac
//! `ConfigImport` and `HostStore+Import`.
//!
//! The library is the one source of truth; the configuration is where hosts
//! come from. A quiet read (`reconcile`) adds a stanza the library has not
//! seen and lets an edited stanza update its host, and a stanza nobody
//! touched never undoes a change made in Tether. Opening asks before the
//! other read (`import_all`), which copies the file over the hosts it names.
//! Neither writes the file.

mod offer;
mod plan;
mod profile;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

pub use self::offer::{Offer, when};
use self::plan::step_entry;
pub use self::plan::{Face, Input, Link, Step, plan};
use self::profile::{bind_key, jump_ids, set_unsupported, unsupported};
use crate::library::{
    Keychain, Library, pair, pairs, security_digest, set_pair, shared_record, swift_date,
    swift_now, text, validate,
};
use crate::ssh_config::{Entry, SshConfig};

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
        let applying = Applying {
            added,
            modified: self.modified(),
            limitations: steps
                .iter()
                .filter_map(step_entry)
                .map(|e| (e.alias.clone(), self.config.import_limitations(&e.alias)))
                .collect(),
            default_user: self.default_user.clone(),
            location: self.location_text(),
        };
        let mut links = self.links();
        self.library.update(self.keychain, true, |state| {
            for step in steps {
                applying.step(state, &mut links, step);
            }
            // Jump hosts name other stanzas' hosts by id: known only once
            // every stanza above has its link.
            for step in steps {
                if let Step::Add(entry) | Step::Take { entry, .. } = step {
                    applying.route(state, &links, entry);
                }
            }
            state["imports"] = imports(&links);
            state["adoptedAliases"] = json!({});
            Ok(())
        })
    }
}

/// What `apply` writes with, read before the library changes.
struct Applying {
    /// Each new stanza's profile, and the password copied for it.
    added: HashMap<String, (Value, Option<String>)>,
    modified: HashMap<String, f64>,
    /// What of each stanza the file says Tether cannot follow, before its
    /// jump hosts are known.
    limitations: HashMap<String, Vec<String>>,
    default_user: String,
    location: String,
}

impl Applying {
    fn step(&self, state: &mut Value, links: &mut BTreeMap<String, Link>, step: &Step) {
        match step {
            Step::Add(entry) => self.add(state, links, entry),
            Step::Take { entry, id, replacing } => {
                self.take(state, links, entry, id, replacing.as_deref());
            }
            Step::Keep { entry, id } => {
                let Some(record) = pair(state, "records", id).cloned() else { return };
                bind_key(entry, &record["profile"], state);
                self.link(links, entry, id);
            }
            Step::Forget(alias) => {
                links.remove(alias);
            }
        }
    }

    fn add(&self, state: &mut Value, links: &mut BTreeMap<String, Link>, entry: &Entry) {
        let Some((mut profile, password)) = self.added.get(&entry.alias).cloned() else {
            return;
        };
        profile["modified"] = json!(self.when(entry));
        set_unsupported(&mut profile, &self.unsupported_before_routes(entry, links));
        if validate(&profile).is_err() {
            return;
        }
        let id = text(&profile, "id");
        set_pair(state, "records", &id, Some(shared_record(&profile)));
        // This machine's own configuration vouches for what it says.
        set_pair(state, "approvals", &id, Some(json!(security_digest(&profile))));
        if let Some(password) = password {
            set_pair(state, "passwordBindings", &id, Some(json!(password)));
        }
        bind_key(entry, &profile, state);
        self.link(links, entry, &id);
    }

    fn take(
        &self,
        state: &mut Value,
        links: &mut BTreeMap<String, Link>,
        entry: &Entry,
        id: &str,
        replacing: Option<&str>,
    ) {
        let Some(mut record) = pair(state, "records", id).cloned() else { return };
        if let Some(replacing) = replacing {
            links.remove(replacing);
        }
        let profile = &mut record["profile"];
        profile["label"] = json!(entry.alias);
        profile["hostname"] = json!(entry.host_name);
        profile["username"] =
            json!(entry.user.clone().unwrap_or_else(|| self.default_user.clone()));
        profile["port"] = json!(entry.port.unwrap_or(22));
        set_unsupported(profile, &self.unsupported_before_routes(entry, links));
        profile["modified"] = json!(self.when(entry));
        if validate(profile).is_err() {
            return;
        }
        record["dirty"] = json!(true);
        let profile = record["profile"].clone();
        set_pair(state, "records", id, Some(record));
        set_pair(state, "approvals", id, Some(json!(security_digest(&profile))));
        bind_key(entry, &profile, state);
        self.link(links, entry, id);
    }

    /// What the stanza cannot follow, its jump hosts named by the links so
    /// far. [`Self::route`] says it again once every stanza is linked.
    fn unsupported_before_routes(
        &self,
        entry: &Entry,
        links: &BTreeMap<String, Link>,
    ) -> Option<Vec<String>> {
        unsupported(self.limitations[&entry.alias].clone(), entry, links)
    }

    /// The jump hosts the stanza names, as the library hosts its hops
    /// became, or none and `proxyjump` when a hop is not one. Approved
    /// again when it changes: the route is part of what was approved.
    fn route(&self, state: &mut Value, links: &BTreeMap<String, Link>, entry: &Entry) {
        let Some(id) = links.get(&entry.alias).map(|link| link.id.clone()) else { return };
        let Some(mut record) = pair(state, "records", &id).cloned() else { return };
        let hops: Vec<Value> =
            jump_ids(entry, links).unwrap_or_default().into_iter().map(Value::from).collect();
        let limits = self.unsupported_before_routes(entry, links);
        let profile = &mut record["profile"];
        let had_hops = profile["jumpHosts"].as_array().cloned().unwrap_or_default();
        let had_limits = profile.get("unsupported").cloned();
        if had_hops == hops && had_limits == limits.as_ref().map(|l| json!(l)) {
            return;
        }
        profile["jumpHosts"] = Value::Array(hops);
        set_unsupported(profile, &limits);
        if validate(profile).is_err() {
            return;
        }
        record["dirty"] = json!(true);
        let profile = record["profile"].clone();
        set_pair(state, "records", &id, Some(record));
        set_pair(state, "approvals", &id, Some(json!(security_digest(&profile))));
    }

    /// When the stanza's file was last written; now, when that cannot be told.
    fn when(&self, entry: &Entry) -> f64 {
        entry.file.as_ref().and_then(|f| self.modified.get(f)).copied().unwrap_or_else(swift_now)
    }

    fn link(&self, links: &mut BTreeMap<String, Link>, entry: &Entry, id: &str) {
        let seen = Face::of_entry(entry, &self.default_user);
        links.insert(
            entry.alias.clone(),
            Link {
                id: id.to_owned(),
                file: entry.file.clone().unwrap_or_else(|| self.location.clone()),
                seen: Some(seen),
            },
        );
    }
}

/// The links, as the snapshot's `imports` keeps them.
fn imports(links: &BTreeMap<String, Link>) -> Value {
    links
        .iter()
        .map(|(alias, l)| {
            let mut value = json!({"id": l.id, "file": l.file});
            if let Some(seen) = &l.seen {
                value["seen"] = seen.json();
            }
            (alias.clone(), value)
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::name_based_uuid;
    use crate::library::tests::{Memory, scratch};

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
        // Its jump host is another stanza of the file: followed, not refused.
        let inside = library.record(&name_based_uuid("host:inside")).unwrap();
        assert_eq!(inside["profile"]["jumpHosts"], json!([name_based_uuid("host:lab")]));
        assert!(inside["profile"].get("unsupported").is_none());
        let approved = &library.snapshot()["approvals"];
        let approval = pair(library.snapshot(), "approvals", &name_based_uuid("host:inside"));
        assert_eq!(
            approval,
            Some(&json!(security_digest(&inside["profile"]))),
            "the route is part of what was approved: {approved}"
        );
        assert!(library.snapshot()["imports"]["lab"]["seen"].is_object());
        // Read again, nothing changed: the same library.
        let before = library.snapshot().clone();
        importer_with(&mut library, &keychain, &dir, "Host lab\n  HostName 10.0.0.4\n  IdentityFile ~/.ssh/id_lab\nHost inside\n  HostName 10.0.0.9\n  ProxyJump lab\n")
            .reconcile()
            .unwrap();
        assert_eq!(library.snapshot(), &before);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The same cases as `HostImportTests.jumpHosts` on the Mac.
    #[test]
    fn a_route_through_a_host_the_library_cannot_name_is_refused_not_skipped() {
        let path = scratch("import-jumps");
        let keychain = Memory::default();
        let mut library = Library::open(&path).unwrap();
        let dir = path.parent().unwrap().to_path_buf();
        // The hop is written after the host that goes through it.
        let text = concat!(
            "Host box\n  HostName 10.0.0.9\n  ProxyJump inner\n",
            "Host named\n  HostName 10.0.0.8\n  ProxyJump admin@outer\n",
            "Host inner\n  HostName 10.0.0.2\n  ProxyJump outer\n",
            "Host outer\n  HostName bastion.example.org\n",
        );
        importer_with(&mut library, &keychain, &dir, text).reconcile().unwrap();
        fn profile_of(library: &Library, alias: &str) -> Value {
            library.record(&name_based_uuid(&format!("host:{alias}"))).unwrap()["profile"].clone()
        }
        let id = |alias: &str| json!(name_based_uuid(&format!("host:{alias}")));
        assert_eq!(profile_of(&library, "box")["jumpHosts"], json!([id("outer"), id("inner")]));
        assert_eq!(profile_of(&library, "inner")["jumpHosts"], json!([id("outer")]));
        // A hop with its own user is not a library host: never dialled
        // straight to its address as though it had no jump.
        assert_eq!(profile_of(&library, "named")["jumpHosts"], json!([]));
        assert_eq!(profile_of(&library, "named")["unsupported"], json!(["proxyjump"]));

        // The chain edited in the file is offered as a ProxyJump line.
        let edited = text.replace("ProxyJump inner\n", "ProxyJump outer\n");
        let importer = importer_with(&mut library, &keychain, &dir, &edited);
        let offer = importer.offer(&|_| "then".into()).unwrap();
        assert_eq!(offer.names, ["box"]);
        assert_eq!(
            offer.diff, " Host box\n-  ProxyJump outer,inner\n+  ProxyJump outer",
            "{}",
            offer.diff
        );
        let mut importer = importer_with(&mut library, &keychain, &dir, &edited);
        importer.import_all().unwrap();
        assert_eq!(profile_of(&library, "box")["jumpHosts"], json!([id("outer")]));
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
