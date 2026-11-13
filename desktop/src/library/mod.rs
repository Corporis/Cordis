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

pub mod authorization;
mod identity;
#[cfg(test)]
mod identity_tests;
pub mod keygen;
mod profile;
mod snapshot;
mod store;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

pub use self::identity::{Conflict, credential_label, synced_key_id};
pub use self::profile::{
    name_based_uuid, new_id, new_profile, security_digest, shared_record, swift_date, swift_now,
    text, validate,
};
use self::profile::{primary_id, remove};
use self::snapshot::{credential_secrets, empty, password_secrets, prune};
pub use self::snapshot::{pair, pairs, set_pair};
use self::store::{connect, read, write};
use crate::hosts::{self, Host};

/// This device's secrets, as the library needs them.
pub trait Keychain {
    fn password(&self, id: &str) -> Result<Option<String>, String>;
    /// Creates or replaces a saved password, labelled `Tether — <address>`.
    fn remember(&self, id: &str, label: &str, password: &str) -> Result<(), String>;
    fn forget_password(&self, id: &str) -> Result<(), String>;
    /// A key or one-time-code seed.
    fn forget_credential(&self, id: &str) -> Result<(), String>;
    /// Creates or replaces a key or one-time-code seed this device keeps.
    fn keep_credential(&self, id: &str, label: &str, value: &str) -> Result<(), String>;
}

/// `IdentityError.storage` and friends, worded as the Mac app words them.
pub const CHANGED_WHILE_OPEN: &str =
    "This host changed while it was open. Reopen its settings before saving.";
pub const DELETED: &str = "This host was deleted. Create a new host to restore it.";
pub const NEEDS_REVIEW: &str = "Review this host’s authentication settings before connecting.";
pub const INVALID: &str = "The host configuration is invalid.";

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
    /// The library ids of the hosts it is reached through, first to last
    /// (`jumpHosts`); `None` leaves them.
    pub jumps: Option<Vec<String>>,
    /// The tunnel's hostname (`tunnel.hostname`): empty takes the tunnel
    /// away, `None` leaves it.
    pub tunnel: Option<String>,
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

    pub fn scope(&self) -> &str {
        &self.scope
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
            jumps: Some(
                profile["jumpHosts"]
                    .as_array()
                    .map(|ids| ids.iter().filter_map(|id| id.as_str().map(str::to_owned)).collect())
                    .unwrap_or_default(),
            ),
            tunnel: Some(text(&profile["tunnel"], "hostname")),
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
        let mut db = connect(&self.path)?;
        let transaction = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| error.to_string())?;
        let scope = read(&transaction, "active-account")?
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| "local".to_owned());
        let saved = read(&transaction, &self.scope)?.unwrap_or_else(empty);
        if scope != self.scope || saved != self.snapshot {
            return Err("The host library changed. Reopen the editor and try again.".into());
        }
        let mut next = self.snapshot.clone();
        change(&mut next)?;
        prune(&mut next);
        if skipping_unchanged && next == self.snapshot {
            return Ok(());
        }
        write(&transaction, &self.scope, &next)?;
        transaction.commit().map_err(|error| error.to_string())?;
        let previous = std::mem::replace(&mut self.snapshot, next);
        self.problem = self.let_go(&db, &previous, keychain);
        Ok(())
    }

    /// Forgets the keychain items `previous` pointed at and the library no
    /// longer does. The first the keychain refused is the problem.
    fn let_go(
        &self,
        db: &rusqlite::Connection,
        previous: &Value,
        keychain: &dyn Keychain,
    ) -> Option<String> {
        let mut released: BTreeSet<String> = credential_secrets(previous)
            .difference(&credential_secrets(&self.snapshot))
            .cloned()
            .collect();
        let mut forgotten: BTreeSet<String> = password_secrets(previous)
            .difference(&password_secrets(&self.snapshot))
            .cloned()
            .collect();
        if !released.is_empty() || !forgotten.is_empty() {
            // Another account's library may point at the same item. Unsure means keep it.
            match self.other_libraries(db) {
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
        problems.into_iter().next()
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
        let profile = self.edited_profile(edit)?;
        validate(&profile)?;
        let id = text(&profile, "id");
        // A refused keychain write must not read as a saved host.
        let password_id = pair(&self.snapshot, "passwordBindings", &id)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(new_id);
        let credential = primary_id(&profile).ok_or(INVALID)?;
        self.update(keychain, false, |state| {
            let existed = pair(state, "records", &id).is_some();
            let mut record =
                pair(state, "records", &id).cloned().unwrap_or_else(|| shared_record(&profile));
            if record["deleted"].as_bool() == Some(true) {
                return Err(DELETED.into());
            }
            if record["conflicts"].as_object().is_some_and(|c| !c.is_empty()) {
                return Err(NEEDS_REVIEW.into());
            }
            let ids = (id.as_str(), password_id.as_str());
            save_password(state, &mut record, edit, &profile, ids, keychain)?;
            if record["profile"] != profile || !existed {
                record["profile"] = profile.clone();
                record["dirty"] = json!(true);
            }
            save_key(state, &mut record, &edit.key, &credential);
            set_pair(state, "records", &id, Some(record));
            set_pair(state, "approvals", &id, Some(json!(security_digest(&profile))));
            Ok(())
        })?;
        Ok(id)
    }

    /// Sets a host's tunnel as a Set Up made it — its hostname and the
    /// identifiers Cloudflare gave it — or takes it away. Approved again:
    /// the route is part of what was approved.
    pub fn set_tunnel(
        &mut self,
        id: &str,
        tunnel: Option<Value>,
        keychain: &dyn Keychain,
    ) -> Result<(), String> {
        self.update(keychain, false, |state| {
            let mut record = pair(state, "records", id)
                .cloned()
                .ok_or_else(|| "The host is no longer in the library.".to_owned())?;
            let profile = &mut record["profile"];
            match &tunnel {
                Some(tunnel) => profile["tunnel"] = tunnel.clone(),
                None => remove(profile, "tunnel"),
            }
            profile["modified"] = json!(swift_now());
            validate(profile)?;
            record["dirty"] = json!(true);
            let profile = record["profile"].clone();
            set_pair(state, "records", id, Some(record));
            set_pair(state, "approvals", id, Some(json!(security_digest(&profile))));
            Ok(())
        })
    }

    /// The profile `edit` saves: the one it opened, unchanged since, or a new
    /// one; with its fields written over and dated when they changed it.
    fn edited_profile(&self, edit: &HostEdit) -> Result<Value, String> {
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
        if let Some(jumps) = &edit.jumps {
            profile["jumpHosts"] = json!(jumps);
        }
        if let Some(tunnel) = &edit.tunnel {
            let name = tunnel.trim_matches(blank);
            if name.is_empty() {
                remove(&mut profile, "tunnel");
            } else if profile["tunnel"]["hostname"].as_str() != Some(name) {
                // Another hostname is another tunnel: the identifiers the old
                // one was set up with no longer describe it.
                profile["tunnel"] = json!({"hostname": name});
            }
        }
        if before.as_ref() != Some(&profile) {
            profile["modified"] = json!(swift_now());
        }
        Ok(profile)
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

/// Keeps the password typed in the editor, or lets go of the saved one.
/// `ids` is the host's and its password binding's.
fn save_password(
    state: &mut Value,
    record: &mut Value,
    edit: &HostEdit,
    profile: &Value,
    (id, password_id): (&str, &str),
    keychain: &dyn Keychain,
) -> Result<(), String> {
    let Some(password) = &edit.password else { return Ok(()) };
    // Letting go of a kept password lets go of it everywhere it went.
    if password.is_empty() && pair(state, "passwordBindings", id).is_some() {
        record["forgetSharedPassword"] = json!(true);
        record["dirty"] = json!(true);
    } else if !password.is_empty() {
        let address = Host {
            hostname: text(profile, "hostname"),
            username: text(profile, "username"),
            port: edit.port,
            ..Host::local()
        }
        .address();
        keychain.remember(password_id, &format!("Tether — {address}"), password)?;
        remove(record, "forgetSharedPassword");
    }
    let bound = (!password.is_empty()).then(|| json!(password_id));
    set_pair(state, "passwordBindings", id, bound);
    Ok(())
}

/// Binds this device's key choice to the host's credential.
fn save_key(state: &mut Value, record: &mut Value, key: &KeyChoice, credential: &str) {
    let previous = pair(state, "bindings", credential).cloned();
    let binding = binding_for(key, credential, previous.as_ref());
    if key_choice_changed(previous.as_ref(), binding.as_ref()) {
        // The key is shared with the other devices; the profile is not what changed.
        record["dirty"] = json!(true);
        remove(record, "syncedKeyDigest");
        if has_key(binding.as_ref()) {
            remove(record, "forgetSharedKey");
        } else {
            record["forgetSharedKey"] = json!(true);
        }
    }
    set_pair(state, "bindings", credential, binding);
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
