//! The host library, written: the Mac `HostStore`'s `update`, `save` and
//! `delete`, on the same `identity.sqlite` and the same `IdentitySnapshot`.
//!
//! The snapshot is edited as JSON rather than as types, so whatever this
//! host does not understand yet — iCloud system fields, device trust, the
//! sync state — goes back exactly as it came. Every change is marked
//! `dirty`, which is what the iCloud sync uploads.
//!
//! Every change goes through [`Library::update`], and so does letting go of
//! what a change leaves behind: a key or password nothing points at any
//! more leaves the keychain once the library no longer needs it — never
//! before, so a failed write cannot leave a host without its key.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::hosts::{self, Host};

/// This device's secrets, as the library needs them.
pub trait Keychain {
    fn password(&self, id: &str) -> Result<Option<String>, String>;
    /// Creates or replaces a saved password, labelled `Tether — <address>`.
    fn remember(&self, id: &str, label: &str, password: &str) -> Result<(), String>;
    fn forget_password(&self, id: &str) -> Result<(), String>;
    /// A key or one-time-code seed.
    fn forget_credential(&self, id: &str) -> Result<(), String>;
}

/// `IdentityError.storage` and friends, worded as the Mac app words them.
pub const CHANGED_WHILE_OPEN: &str =
    "This host changed while it was open. Reopen its settings before saving.";
pub const DELETED: &str = "This host was deleted. Create a new host to restore it.";
pub const NEEDS_REVIEW: &str = "Review this host’s authentication settings before connecting.";
pub const INVALID: &str = "The host configuration is invalid.";

/// Seconds from 1970 to 2001: a Swift `Date` is encoded from the latter.
const SWIFT_EPOCH: f64 = 978_307_200.0;

pub struct Library {
    path: PathBuf,
    scope: String,
    snapshot: Value,
    /// What the last change could not do — a keychain item it could not let go of.
    pub problem: Option<String>,
}

/// How this device logs in to a host it is saving.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyChoice {
    /// A key kept in this device's keychain.
    Keychain(String),
    /// An `IdentityFile`, as written.
    File(String),
    /// Whichever of ssh's default key files exist.
    Default,
    /// Whatever the server asks for.
    None,
}

/// What the host editor saves. `original` is the profile and binding as the
/// editor read them; a host changed since is not this save's to overwrite.
#[derive(Clone, Debug)]
pub struct HostEdit {
    pub id: Option<String>,
    pub original: Option<(Value, Option<Value>)>,
    pub label: String,
    pub hostname: String,
    pub username: String,
    pub port: u16,
    pub key: KeyChoice,
    /// `Some("")` lets go of a saved password; `None` leaves it.
    pub password: Option<String>,
    /// The account identity's name, the confirmation policy and the OTP
    /// challenge, edited on a host the library already has; `None` leaves them.
    pub identity: Option<String>,
    pub confirmation: Option<String>,
    pub otp_prompt: Option<String>,
}

impl Library {
    /// Opens the library, creating it when this machine has none.
    pub fn open(path: &Path) -> Result<Self, String> {
        let db = connect(path)?;
        let scope = read(&db, "active-account")?
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| "local".to_owned());
        let snapshot = read(&db, &scope)?.unwrap_or_else(empty);
        Ok(Self { path: path.to_path_buf(), scope, snapshot, problem: None })
    }

    pub fn snapshot(&self) -> &Value {
        &self.snapshot
    }

    pub fn hosts(&self) -> Vec<Host> {
        hosts::hosts(&self.snapshot)
    }

    pub fn record(&self, id: &str) -> Option<&Value> {
        pair(&self.snapshot, "records", id)
    }

    /// The profile and this device's binding for a host: what an editor
    /// holds on to, to tell whether the host changed while it was open.
    pub fn original(&self, id: &str) -> Option<(Value, Option<Value>)> {
        let profile = self.record(id)?.get("profile")?.clone();
        let binding =
            primary_id(&profile).and_then(|c| pair(&self.snapshot, "bindings", &c)).cloned();
        Some((profile, binding))
    }

    /// The host as it stands, ready to edit: what the editor opens and what
    /// keeping a password saves over.
    pub fn edit_of(&self, id: &str) -> Option<HostEdit> {
        let (profile, binding) = self.original(id)?;
        let key = match &binding {
            Some(b) if b["secretID"].is_string() => KeyChoice::Keychain(text(b, "secretID")),
            Some(b) if b["keyPath"].is_string() => KeyChoice::File(text(b, "keyPath")),
            Some(b) if b["defaultKeys"].as_bool() == Some(true) => KeyChoice::Default,
            _ => KeyChoice::None,
        };
        Some(HostEdit {
            id: Some(id.to_owned()),
            label: text(&profile, "label"),
            hostname: text(&profile, "hostname"),
            username: text(&profile, "username"),
            port: profile["port"].as_u64().and_then(|p| u16::try_from(p).ok()).unwrap_or(22),
            key,
            password: None,
            identity: profile["authentication"]["identity"]["name"].as_str().map(str::to_owned),
            confirmation: profile["authentication"]["confirmation"].as_str().map(str::to_owned),
            otp_prompt: profile["authentication"]["otpPrompt"].as_str().map(str::to_owned),
            original: Some((profile, binding)),
        })
    }

    /// Applies `change`, prunes what it leaves behind, writes, and lets go of
    /// the keychain items nothing points at any more.
    pub fn update(
        &mut self,
        keychain: &dyn Keychain,
        skipping_unchanged: bool,
        change: impl FnOnce(&mut Value) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut next = self.snapshot.clone();
        change(&mut next)?;
        prune(&mut next);
        if skipping_unchanged && next == self.snapshot {
            return Ok(());
        }
        let db = connect(&self.path)?;
        write(&db, &self.scope, &next)?;
        let mut released: BTreeSet<String> = credential_secrets(&self.snapshot)
            .difference(&credential_secrets(&next))
            .cloned()
            .collect();
        let mut forgotten: BTreeSet<String> = password_secrets(&self.snapshot)
            .difference(&password_secrets(&next))
            .cloned()
            .collect();
        self.snapshot = next;
        if !released.is_empty() || !forgotten.is_empty() {
            // Another account's library may point at the same item. Unsure means keep it.
            match self.other_libraries(&db) {
                Ok(others) => {
                    for library in others {
                        released.retain(|id| !credential_secrets(&library).contains(id));
                        forgotten.retain(|id| !password_secrets(&library).contains(id));
                    }
                }
                Err(_) => {
                    released.clear();
                    forgotten.clear();
                }
            }
        }
        // Each on its own: one the keychain refuses is no reason to keep the others.
        let mut problems = Vec::new();
        for id in &released {
            problems.extend(keychain.forget_credential(id).err());
        }
        for id in &forgotten {
            problems.extend(keychain.forget_password(id).err());
        }
        self.problem = problems.into_iter().next();
        Ok(())
    }

    fn other_libraries(&self, db: &rusqlite::Connection) -> Result<Vec<Value>, String> {
        let mut statement =
            db.prepare("SELECT scope, value FROM state").map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)))
            .map_err(|e| e.to_string())?;
        let mut libraries = Vec::new();
        for row in rows {
            let (scope, bytes) = row.map_err(|e| e.to_string())?;
            if scope != "active-account" && scope != self.scope {
                libraries.push(serde_json::from_slice(&bytes).map_err(|e| e.to_string())?);
            }
        }
        Ok(libraries)
    }

    /// `HostStore.save`: a new host, or the one the editor opened.
    pub fn save(&mut self, edit: &HostEdit, keychain: &dyn Keychain) -> Result<String, String> {
        let mut profile = match (&edit.id, &edit.original) {
            (Some(id), Some((original, binding))) => {
                let current = self.original(id);
                if current.as_ref() != Some(&(original.clone(), binding.clone())) {
                    return Err(CHANGED_WHILE_OPEN.into());
                }
                original.clone()
            }
            _ => {
                let label = if edit.label.is_empty() { &edit.hostname } else { &edit.label };
                let key = matches!(edit.key, KeyChoice::Keychain(_))
                    || matches!(&edit.key, KeyChoice::File(path) if !path.trim().is_empty());
                new_profile(&new_id(), label, &edit.hostname, &edit.username, edit.port, key)
            }
        };
        let before = edit.original.as_ref().map(|(profile, _)| profile.clone());
        let blank = |c: char| c == ' ' || c == '\t';
        profile["label"] = json!(if edit.label.is_empty() { &edit.hostname } else { &edit.label });
        profile["hostname"] = json!(edit.hostname.trim_matches(blank));
        profile["username"] = json!(edit.username.trim_matches(blank));
        profile["port"] = json!(edit.port);
        let authentication = &mut profile["authentication"];
        if let Some(name) = &edit.identity {
            authentication["identity"]["name"] = json!(name);
        }
        if let Some(policy) = &edit.confirmation {
            authentication["confirmation"] = json!(policy);
        }
        if let Some(prompt) = &edit.otp_prompt {
            authentication["otpPrompt"] = json!(prompt);
        }
        if before.as_ref() != Some(&profile) {
            profile["modified"] = json!(swift_now());
        }
        validate(&profile)?;
        let id = text(&profile, "id");
        // A refused keychain write must not read as a saved host.
        let password_id = pair(&self.snapshot, "passwordBindings", &id)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(new_id);
        if let Some(password) = edit.password.as_deref().filter(|p| !p.is_empty()) {
            let address = Host {
                hostname: text(&profile, "hostname"),
                username: text(&profile, "username"),
                port: edit.port,
                ..Host::local()
            }
            .address();
            keychain.remember(&password_id, &format!("Tether — {address}"), password)?;
        }
        let credential = primary_id(&profile).ok_or(INVALID)?;
        self.update(keychain, false, |state| {
            let existed = pair(state, "records", &id).is_some();
            let mut record =
                pair(state, "records", &id).cloned().unwrap_or_else(|| shared_record(&profile));
            if let Some(password) = &edit.password {
                // Letting go of a kept password lets go of it everywhere it went.
                if password.is_empty() && pair(state, "passwordBindings", &id).is_some() {
                    record["forgetSharedPassword"] = json!(true);
                    record["dirty"] = json!(true);
                } else if !password.is_empty() {
                    remove(&mut record, "forgetSharedPassword");
                }
                let bound = (!password.is_empty()).then(|| json!(password_id));
                set_pair(state, "passwordBindings", &id, bound);
            }
            if record["deleted"].as_bool() == Some(true) {
                return Err(DELETED.into());
            }
            if record["conflicts"].as_object().is_some_and(|c| !c.is_empty()) {
                return Err(NEEDS_REVIEW.into());
            }
            if record["profile"] != profile || !existed {
                record["profile"] = profile.clone();
                record["dirty"] = json!(true);
            }
            let previous = pair(state, "bindings", &credential).cloned();
            let binding = binding_for(&edit.key, &credential, previous.as_ref());
            if key_choice_changed(previous.as_ref(), binding.as_ref()) {
                // The key is shared with the other devices; the profile is not what changed.
                record["dirty"] = json!(true);
                remove(&mut record, "syncedKeyDigest");
                if has_key(binding.as_ref()) {
                    remove(&mut record, "forgetSharedKey");
                } else {
                    record["forgetSharedKey"] = json!(true);
                }
            }
            set_pair(state, "bindings", &credential, binding);
            set_pair(state, "records", &id, Some(record));
            set_pair(state, "approvals", &id, Some(json!(security_digest(&profile))));
            Ok(())
        })?;
        Ok(id)
    }

    /// Its key, code seed and password go with it: `update` lets go of
    /// whatever the deleted host was the last thing pointing at.
    pub fn delete(&mut self, id: &str, keychain: &dyn Keychain) -> Result<(), String> {
        self.update(keychain, false, |state| {
            let Some(mut record) = pair(state, "records", id).cloned() else { return Ok(()) };
            record["deleted"] = json!(true);
            record["dirty"] = json!(true);
            record["conflicts"] = json!({});
            set_pair(state, "records", id, Some(record));
            Ok(())
        })
    }
}

/// How this device logs in, as a binding (`HostStore.binding(for:)`).
fn binding_for(key: &KeyChoice, credential: &str, previous: Option<&Value>) -> Option<Value> {
    match key {
        KeyChoice::Keychain(secret) => {
            let mut binding = json!({"credentialID": credential, "secretID": secret});
            if let Some(public) = previous
                .filter(|p| p["secretID"].as_str() == Some(secret))
                .and_then(|p| p.get("publicKey"))
            {
                binding["publicKey"] = public.clone();
            }
            Some(binding)
        }
        KeyChoice::File(path) if !path.trim().is_empty() => {
            Some(json!({"credentialID": credential, "keyPath": path}))
        }
        KeyChoice::Default => Some(json!({"credentialID": credential, "defaultKeys": true})),
        _ => None,
    }
}

fn has_key(binding: Option<&Value>) -> bool {
    let Some(binding) = binding else { return false };
    binding.get("secretID").is_some_and(|s| !s.is_null())
        || binding["keyPath"].as_str().is_some_and(|p| !p.trim().is_empty())
        || binding["defaultKeys"].as_bool() == Some(true)
}

fn key_choice_changed(previous: Option<&Value>, binding: Option<&Value>) -> bool {
    let field =
        |b: Option<&Value>, key: &str| b.and_then(|b| b.get(key)).filter(|v| !v.is_null()).cloned();
    ["secretID", "keyPath", "defaultKeys"]
        .iter()
        .any(|key| field(previous, key) != field(binding, key))
}

/// `HostStore.newProfile`: how `ssh` would treat it — no extra confirmation,
/// no second factor — until someone says otherwise.
pub fn new_profile(
    id: &str,
    label: &str,
    hostname: &str,
    username: &str,
    port: u16,
    key: bool,
) -> Value {
    let identity = json!({"id": new_id(), "name": label});
    let primary = json!({
        "id": new_id(),
        "identityID": identity["id"],
        "purpose": if key { "ssh" } else { "password" },
        "portability": "deviceBound",
        "exportable": false,
    });
    json!({
        "id": id,
        "label": label,
        "hostname": hostname,
        "port": port,
        "username": username,
        "tags": [],
        "jumpHosts": [],
        "authentication": {
            "id": new_id(),
            "identity": identity,
            "primary": primary,
            "confirmation": "automatic",
            "otpPrompt": "Verification code:",
        },
        "modified": swift_now(),
    })
}

/// `SharedHostRecord(profile:)`: new, and so waiting to be uploaded.
pub fn shared_record(profile: &Value) -> Value {
    json!({"profile": profile, "deleted": false, "dirty": true, "conflicts": {}})
}

/// `HostProfile.validate`.
pub fn validate(profile: &Value) -> Result<(), String> {
    let field = |key: &str| profile[key].as_str().unwrap_or_default();
    let (hostname, username, label) = (field("hostname"), field("username"), field("label"));
    let authentication = &profile["authentication"];
    let primary = &authentication["primary"];
    let jumps: Vec<&Value> =
        profile["jumpHosts"].as_array().map(|j| j.iter().collect()).unwrap_or_default();
    let unique: BTreeSet<String> = jumps.iter().map(|j| j.to_string()).collect();
    let valid = !hostname.is_empty()
        && !username.is_empty()
        && profile["port"].as_u64().is_some_and(|p| (1..=65535).contains(&p))
        && !hostname.starts_with('-')
        && !username.starts_with('-')
        && !hostname.chars().any(char::is_whitespace)
        && !username.chars().any(char::is_whitespace)
        && !label.contains(['\n', '\r'])
        && !jumps.iter().any(|j| j.as_str() == Some(field("id")))
        && unique.len() == jumps.len()
        && primary["identityID"] == authentication["identity"]["id"]
        && matches!(primary["purpose"].as_str(), Some("ssh" | "password"))
        && (authentication.get("otp").is_none_or(Value::is_null)
            || authentication["otp"]["purpose"].as_str() == Some("totp"));
    if valid { Ok(()) } else { Err(INVALID.into()) }
}

/// `HostProfile.securityDigest`: endpoint, user, route and the whole
/// authentication policy, hashed as Swift's `JSONEncoder` writes them with
/// sorted keys. Cosmetic edits need no new approval.
pub fn security_digest(profile: &Value) -> String {
    let mut copy = profile.clone();
    copy["label"] = json!("");
    copy["tags"] = json!([]);
    remove(&mut copy, "modified");
    let mut text = String::new();
    canonical(&copy, &mut text);
    hex(&Sha256::digest(text.as_bytes()))
}

/// Swift's `JSONEncoder` with `.sortedKeys`: compact, keys in order, and
/// `/` escaped. Sorted here rather than trusted to the map, which another
/// crate in the build may have switched to insertion order.
fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            out.push('{');
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                canonical(&Value::String(key.clone()), out);
                out.push(':');
                canonical(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        Value::String(_) => out.push_str(&value.to_string().replace('/', "\\/")),
        _ => out.push_str(&value.to_string()),
    }
}

/// `nameBasedUUID`: SHA-256 of the name, shaped as a version 5 UUID, so two
/// devices naming the same thing agree on it.
pub fn name_based_uuid(name: &str) -> String {
    let mut digest: [u8; 16] =
        Sha256::digest(name.as_bytes())[..16].try_into().expect("sixteen bytes");
    digest[6] = (digest[6] & 0x0F) | 0x50;
    digest[8] = (digest[8] & 0x3F) | 0x80;
    uuid::Uuid::from_bytes(digest).hyphenated().to_string().to_uppercase()
}

/// A fresh identifier, spelled as Swift's `uuidString`.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().hyphenated().to_string().to_uppercase()
}

/// Now, as a Swift `Date` encodes it.
pub fn swift_now() -> f64 {
    swift_date(std::time::SystemTime::now())
}

pub fn swift_date(time: std::time::SystemTime) -> f64 {
    let unix = time.duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    unix - SWIFT_EPOCH
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

fn remove(value: &mut Value, key: &str) {
    if let Some(map) = value.as_object_mut() {
        map.remove(key);
    }
}

fn primary_id(profile: &Value) -> Option<String> {
    profile["authentication"]["primary"]["id"].as_str().map(str::to_owned)
}

/// One value of a Swift dictionary keyed by UUID: `[key, value, key, value, …]`.
pub fn pair<'a>(snapshot: &'a Value, field: &str, key: &str) -> Option<&'a Value> {
    let list = snapshot[field].as_array()?;
    list.chunks(2).find(|p| p[0].as_str() == Some(key)).and_then(|p| p.get(1))
}

/// Sets or removes one value of a Swift dictionary keyed by UUID.
pub fn set_pair(snapshot: &mut Value, field: &str, key: &str, value: Option<Value>) {
    let mut list: Vec<Value> = snapshot[field].as_array().cloned().unwrap_or_default();
    let at = list.chunks(2).position(|p| p[0].as_str() == Some(key));
    match (at, value) {
        (Some(index), Some(value)) => list[index * 2 + 1] = value,
        (Some(index), None) => {
            list.drain(index * 2..index * 2 + 2);
        }
        (None, Some(value)) => list.extend([json!(key), value]),
        (None, None) => {}
    }
    snapshot[field] = Value::Array(list);
}

/// Every `(key, value)` of a Swift dictionary keyed by UUID.
pub fn pairs(snapshot: &Value, field: &str) -> Vec<(String, Value)> {
    snapshot[field]
        .as_array()
        .map(|list| {
            list.chunks(2)
                .filter_map(|p| Some((p.first()?.as_str()?.to_owned(), p.get(1)?.clone())))
                .collect()
        })
        .unwrap_or_default()
}

/// `IdentitySnapshot.prune`: drops what this device kept for hosts deleted
/// here or elsewhere, or for credentials a host no longer names. A host
/// that vanished with an iCloud reset keeps its keys.
fn prune(snapshot: &mut Value) {
    let records = pairs(snapshot, "records");
    let live: BTreeSet<String> = records
        .iter()
        .filter(|(_, r)| r["deleted"].as_bool() != Some(true))
        .map(|(id, _)| id.clone())
        .collect();
    let keeping: Vec<&(String, Value)> = records
        .iter()
        .filter(|(_, r)| {
            r["deleted"].as_bool() != Some(true) || r["vanished"].as_bool() == Some(true)
        })
        .collect();
    let credentials: BTreeSet<String> = keeping
        .iter()
        .flat_map(|(_, r)| {
            let authentication = &r["profile"]["authentication"];
            [&authentication["primary"]["id"], &authentication["otp"]["id"]]
                .into_iter()
                .filter_map(|id| id.as_str().map(str::to_owned))
        })
        .collect();
    let kept: BTreeSet<&String> = keeping.iter().map(|(id, _)| id).collect();
    let all: BTreeSet<&String> = records.iter().map(|(id, _)| id).collect();
    retain_pairs(snapshot, "bindings", |key, _| credentials.contains(key));
    retain_pairs(snapshot, "passwordBindings", |key, _| kept.contains(&key.to_owned()));
    retain_pairs(snapshot, "approvals", |key, _| live.contains(key));
    if let Some(aliases) = snapshot["adoptedAliases"].as_object_mut() {
        aliases.retain(|_, id| id.as_str().is_some_and(|id| live.contains(id)));
    }
    // A link to a deleted host is kept: it stops its stanza bringing it back.
    if let Some(imports) = snapshot["imports"].as_object_mut() {
        imports
            .retain(|_, link| link["id"].as_str().is_some_and(|id| all.contains(&id.to_owned())));
    }
}

fn retain_pairs(snapshot: &mut Value, field: &str, keep: impl Fn(&str, &Value) -> bool) {
    let Some(list) = snapshot[field].as_array() else { return };
    let kept: Vec<Value> = list
        .chunks(2)
        .filter(|p| p.len() == 2 && p[0].as_str().is_some_and(|k| keep(k, &p[1])))
        .flat_map(|p| p.iter().cloned())
        .collect();
    snapshot[field] = Value::Array(kept);
}

/// Keys and code seeds this library points at, and this device's approval identity.
fn credential_secrets(snapshot: &Value) -> BTreeSet<String> {
    pairs(snapshot, "bindings")
        .iter()
        .filter_map(|(_, b)| b["secretID"].as_str().map(str::to_owned))
        .chain(snapshot["trust"]["secretID"].as_str().map(str::to_owned))
        .collect()
}

fn password_secrets(snapshot: &Value) -> BTreeSet<String> {
    pairs(snapshot, "passwordBindings")
        .iter()
        .filter_map(|(_, p)| p.as_str().map(str::to_owned))
        .collect()
}

/// `IdentitySnapshot()`, as Swift encodes it.
fn empty() -> Value {
    let mut trust = Map::new();
    trust.insert("peers".into(), json!([]));
    trust.insert("consumed".into(), json!([]));
    trust.insert("localRevoked".into(), json!(false));
    trust.insert("revocations".into(), json!([]));
    json!({
        "records": [], "bindings": [], "approvals": [], "passwordBindings": [],
        "adoptedAliases": {}, "trust": trust, "authorizations": [],
    })
}

/// The database as the Mac app opens it: private to this account, WAL,
/// every commit synchronous.
fn connect(path: &Path) -> Result<rusqlite::Connection, String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        private(dir, 0o700);
    }
    let db = rusqlite::Connection::open(path).map_err(|e| e.to_string())?;
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
         CREATE TABLE IF NOT EXISTS state (scope TEXT PRIMARY KEY, value BLOB NOT NULL);",
    )
    .map_err(|e| e.to_string())?;
    private(path, 0o600);
    Ok(db)
}

#[cfg(unix)]
fn private(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn private(_path: &Path, _mode: u32) {}

fn read(db: &rusqlite::Connection, scope: &str) -> Result<Option<Value>, String> {
    let mut statement =
        db.prepare("SELECT value FROM state WHERE scope = ?1").map_err(|e| e.to_string())?;
    let mut rows = statement.query([scope]).map_err(|e| e.to_string())?;
    match rows.next().map_err(|e| e.to_string())? {
        Some(row) => {
            let bytes: Vec<u8> = row.get(0).map_err(|e| e.to_string())?;
            serde_json::from_slice(&bytes).map(Some).map_err(|e| e.to_string())
        }
        None => Ok(None),
    }
}

fn write(db: &rusqlite::Connection, scope: &str, value: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    db.execute(
        "INSERT INTO state(scope, value) VALUES(?1, ?2) ON CONFLICT(scope) DO UPDATE SET value = excluded.value",
        rusqlite::params![scope, bytes],
    )
    .map(drop)
    .map_err(|e| format!("Could not persist identity data ({e})."))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use super::*;

    /// A keychain in memory.
    #[derive(Default)]
    pub struct Memory {
        pub passwords: RefCell<BTreeMap<String, String>>,
        pub credentials: RefCell<BTreeSet<String>>,
    }

    impl Keychain for Memory {
        fn password(&self, id: &str) -> Result<Option<String>, String> {
            Ok(self.passwords.borrow().get(id).cloned())
        }
        fn remember(&self, id: &str, _label: &str, password: &str) -> Result<(), String> {
            self.passwords.borrow_mut().insert(id.into(), password.into());
            Ok(())
        }
        fn forget_password(&self, id: &str) -> Result<(), String> {
            self.passwords.borrow_mut().remove(id);
            Ok(())
        }
        fn forget_credential(&self, id: &str) -> Result<(), String> {
            self.credentials.borrow_mut().remove(id);
            Ok(())
        }
    }

    pub fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tether-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("identity.sqlite")
    }

    fn edit(label: &str, key: KeyChoice, password: Option<&str>) -> HostEdit {
        HostEdit {
            id: None,
            original: None,
            label: label.into(),
            hostname: " w.example ".into(),
            username: "ada".into(),
            port: 22,
            key,
            password: password.map(str::to_owned),
            identity: None,
            confirmation: None,
            otp_prompt: None,
        }
    }

    #[test]
    fn a_new_host_is_saved_dirty_approved_and_read_back() {
        let path = scratch("library-new");
        let keychain = Memory::default();
        let mut library = Library::open(&path).unwrap();
        let id = library
            .save(&edit("web", KeyChoice::File("~/.ssh/work".into()), Some("pw")), &keychain)
            .unwrap();
        let reopened = Library::open(&path).unwrap();
        let record = reopened.record(&id).unwrap();
        assert_eq!(record["dirty"], json!(true));
        assert_eq!(record["profile"]["hostname"], json!("w.example"));
        assert_eq!(record["profile"]["authentication"]["primary"]["purpose"], json!("ssh"));
        let digest = pair(reopened.snapshot(), "approvals", &id).unwrap();
        assert_eq!(digest, &json!(security_digest(&record["profile"])));
        let host = reopened.hosts().into_iter().find(|h| h.id == id).unwrap();
        assert_eq!(host.key_path.as_deref(), Some("~/.ssh/work"));
        assert_eq!(keychain.password(&host.password_id).unwrap().as_deref(), Some("pw"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_host_changed_while_open_is_not_overwritten() {
        let path = scratch("library-stale");
        let keychain = Memory::default();
        let mut library = Library::open(&path).unwrap();
        let id = library.save(&edit("web", KeyChoice::Default, None), &keychain).unwrap();
        let opened = library.original(&id);
        let mut first = edit("renamed", KeyChoice::Default, None);
        first.id = Some(id.clone());
        first.original = opened.clone();
        library.save(&first, &keychain).unwrap();
        let mut second = edit("again", KeyChoice::Default, None);
        second.id = Some(id.clone());
        second.original = opened;
        assert_eq!(library.save(&second, &keychain), Err(CHANGED_WHILE_OPEN.into()));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_kept_password_is_saved_over_the_host_as_it_stands() {
        let path = scratch("library-keep");
        let keychain = Memory::default();
        let mut library = Library::open(&path).unwrap();
        let id = library
            .save(&edit("web", KeyChoice::File("~/.ssh/work".into()), None), &keychain)
            .unwrap();
        let mut keep = library.edit_of(&id).unwrap();
        assert_eq!(keep.key, KeyChoice::File("~/.ssh/work".into()));
        keep.password = Some("typed".into());
        library.save(&keep, &keychain).unwrap();
        let host = library.hosts().into_iter().next().unwrap();
        assert_ne!(host.password_id, id, "a binding of its own, as the Mac app makes");
        assert_eq!(keychain.password(&host.password_id).unwrap().as_deref(), Some("typed"));
        assert_eq!(host.key_path.as_deref(), Some("~/.ssh/work"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn deleting_a_host_lets_go_of_its_password_and_key() {
        let path = scratch("library-delete");
        let keychain = Memory::default();
        keychain.credentials.borrow_mut().insert("SECRET".into());
        let mut library = Library::open(&path).unwrap();
        let id = library
            .save(&edit("web", KeyChoice::Keychain("SECRET".into()), Some("pw")), &keychain)
            .unwrap();
        assert_eq!(keychain.passwords.borrow().len(), 1);
        library.delete(&id, &keychain).unwrap();
        assert!(keychain.passwords.borrow().is_empty());
        assert!(keychain.credentials.borrow().is_empty());
        assert!(library.hosts().is_empty());
        assert_eq!(library.record(&id).unwrap()["deleted"], json!(true));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn letting_go_of_a_saved_password_withdraws_it_everywhere() {
        let path = scratch("library-forget");
        let keychain = Memory::default();
        let mut library = Library::open(&path).unwrap();
        let id = library.save(&edit("web", KeyChoice::None, Some("pw")), &keychain).unwrap();
        let mut forget = edit("web", KeyChoice::None, Some(""));
        forget.id = Some(id.clone());
        forget.original = library.original(&id);
        library.save(&forget, &keychain).unwrap();
        assert!(keychain.passwords.borrow().is_empty());
        assert_eq!(library.record(&id).unwrap()["forgetSharedPassword"], json!(true));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn digests_and_names_match_swift() {
        // `nameBasedUUID("host:lab")`, as the Mac app computes it.
        assert_eq!(name_based_uuid("host:lab"), "4327C403-623F-501E-9AA7-49BFB1F52E09");
        let profile = json!({"id": "A", "label": "x", "hostname": "h/1", "port": 22, "tags": ["t"], "modified": 1.5});
        let mut text = String::new();
        let mut copy = profile.clone();
        copy["label"] = json!("");
        copy["tags"] = json!([]);
        remove(&mut copy, "modified");
        canonical(&copy, &mut text);
        assert_eq!(text, r#"{"hostname":"h\/1","id":"A","label":"","port":22,"tags":[]}"#);
        assert_eq!(security_digest(&profile), hex(&Sha256::digest(text.as_bytes())));
    }
}
