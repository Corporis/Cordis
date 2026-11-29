//! What the Apple services hand the library (Decisions/0029): records iCloud
//! fetched, its receipts for records sent, a library it removed or reset,
//! and the sync engine's own state. Swift fetches and sends; this applies,
//! so the library has one writer.

use serde_json::{Value, json};

use super::merge::merge;
use super::profile::{remove, security_digest, text, validate};
use super::shared::{
    CLEARED, digest, synced_code_id, synced_password_id, take_code, take_key, take_password,
};
use super::snapshot::{credential_secrets, pair, pairs, password_secrets, set_pair};
use super::{INVALID, Keychain, Library};

/// A record as the Apple services hand one over: its profile is the text
/// the iCloud record carried, read here and nowhere else.
struct Carried {
    id: String,
    profile: Value,
    deleted: bool,
    system_fields: Value,
}

fn carried(change: &Value) -> Result<Carried, String> {
    let profile: Value = change["profile"]
        .as_str()
        .and_then(|text| serde_json::from_str(text).ok())
        .ok_or(INVALID)?;
    let id = text(&profile, "id");
    let named = change["id"].as_str();
    if id.is_empty() || named.is_some_and(|named| named != id) {
        return Err(INVALID.into());
    }
    let system_fields = match &change["systemFields"] {
        Value::Null => Value::Null,
        Value::String(fields) => json!(fields),
        _ => return Err(INVALID.into()),
    };
    Ok(Carried { id, profile, deleted: change["deleted"].as_bool() == Some(true), system_fields })
}

impl Library {
    /// One change the Apple services were handed, applied. `Err` names what
    /// could not be.
    pub fn apply(&mut self, change: &Value, keychain: &dyn Keychain) -> Result<(), String> {
        match change["kind"].as_str().unwrap_or_default() {
            "receive" => self.receive(change, keychain),
            "sent" => self.sent(change, keychain),
            "vanish" => self.vanish(&change["ids"], keychain),
            "reupload" => self.reupload(keychain),
            "syncState" => self.set_sync_state(&change["data"], keychain),
            "account" => {
                let scope = change["scope"].as_str().unwrap_or_default();
                let import = change["importLocal"].as_bool() == Some(true);
                self.switch_account(scope, import, keychain)
            }
            "trust" => self.set_trust(change, keychain),
            "credentials" => self.adopt_credentials(&change["items"], keychain),
            kind => {
                Err(format!("The Apple services sent a change Tether does not know (“{kind}”)."))
            }
        }
    }

    /// A record iCloud fetched: met with this device's copy, trusted — the
    /// private database is this Apple ID — and its secrets kept.
    fn receive(&mut self, change: &Value, keychain: &dyn Keychain) -> Result<(), String> {
        let record = carried(change)?;
        let secret = |key: &str| change[key].as_str();
        let taken = self.update(keychain, false, |state| {
            meet(state, &record)?;
            trust(state, &record.id);
            if record.deleted {
                return Ok(());
            }
            if let Some(key) = secret("privateKey") {
                take_key(state, &record.id, key, keychain)?;
            }
            if let Some(password) = secret("password") {
                take_password(state, &record.id, password, keychain)?;
            }
            match secret("code") {
                Some(code) => take_code(state, &record.id, code, keychain),
                None => Ok(()),
            }
        });
        let Err(error) = taken else { return Ok(()) };
        let leftover = self.forget_untaken(&record.id, keychain).map(|e| format!(" {e}"));
        Err(format!(
            "A host from iCloud could not be taken: {error}{}",
            leftover.unwrap_or_default()
        ))
    }

    /// A password or seed written for a record that could not be taken is
    /// nobody's, unless the library already points at it.
    fn forget_untaken(&self, host: &str, keychain: &dyn Keychain) -> Option<String> {
        let (password, code) = (synced_password_id(host), synced_code_id(host));
        let mut refused = None;
        if !password_secrets(&self.snapshot).contains(&password) {
            refused = keychain.forget_password(&password).err();
        }
        if !credential_secrets(&self.snapshot).contains(&code) {
            refused = refused.or(keychain.forget_credential(&code).err());
        }
        refused
    }

    /// iCloud's receipt for a record: what it carried is what counts as
    /// sent, so an edit made while it was on its way still goes.
    fn sent(&mut self, change: &Value, keychain: &dyn Keychain) -> Result<(), String> {
        let record = carried(change)?;
        self.update(keychain, false, |state| {
            let Some(mut current) = pair(state, "records", &record.id).cloned() else {
                return Ok(());
            };
            current["base"] = record.profile.clone();
            match &record.system_fields {
                Value::Null => remove(&mut current, "systemFields"),
                fields => current["systemFields"] = fields.clone(),
            }
            let deleted = current["deleted"].as_bool() == Some(true);
            current["dirty"] =
                json!(current["profile"] != record.profile || deleted != record.deleted);
            for (field, synced, forget) in [
                ("privateKey", "syncedKeyDigest", "forgetSharedKey"),
                ("password", "syncedPasswordDigest", "forgetSharedPassword"),
                ("code", "syncedCodeDigest", "forgetSharedCode"),
            ] {
                match change[field].as_str() {
                    Some("") => {
                        remove(&mut current, forget);
                        current[synced] = json!(CLEARED);
                    }
                    Some(secret) => current[synced] = json!(digest(secret)),
                    None => {}
                }
            }
            set_pair(state, "records", &record.id, Some(current));
            Ok(())
        })
        .map_err(|error| format!("iCloud's receipt for a host could not be kept: {error}"))
    }

    /// Hosts iCloud removed on its own — a purged library, records gone
    /// without a tombstone. They go, but the keys this device made for
    /// them stay. `ids` null is every host.
    fn vanish(&mut self, ids: &Value, keychain: &dyn Keychain) -> Result<(), String> {
        let named: Option<Vec<&str>> =
            ids.as_array().map(|ids| ids.iter().filter_map(Value::as_str).collect());
        self.update(keychain, false, |state| {
            for (id, mut record) in pairs(state, "records") {
                let chosen = named.as_ref().is_none_or(|named| named.contains(&id.as_str()));
                if !chosen || record["deleted"].as_bool() == Some(true) {
                    continue;
                }
                record["deleted"] = json!(true);
                record["dirty"] = json!(false);
                record["vanished"] = json!(true);
                set_pair(state, "records", &id, Some(record));
            }
            Ok(())
        })
    }

    /// After an encrypted-data reset the zone is gone, but nothing was
    /// meant to be deleted: this device's copy goes back up whole.
    fn reupload(&mut self, keychain: &dyn Keychain) -> Result<(), String> {
        self.update(keychain, false, |state| {
            for (id, mut record) in pairs(state, "records") {
                for field in [
                    "systemFields",
                    "base",
                    "syncedKeyDigest",
                    "syncedPasswordDigest",
                    "syncedCodeDigest",
                ] {
                    remove(&mut record, field);
                }
                record["dirty"] = json!(true);
                set_pair(state, "records", &id, Some(record));
            }
            Ok(())
        })
    }

    /// How far the sync engine has read, as it encodes that; `null` reads
    /// the whole library again.
    fn set_sync_state(&mut self, data: &Value, keychain: &dyn Keychain) -> Result<(), String> {
        if !(data.is_null() || data.is_string()) {
            return Err(INVALID.into());
        }
        self.update(keychain, true, |state| {
            match data {
                Value::Null => remove(state, "syncState"),
                data => state["syncState"] = data.clone(),
            }
            Ok(())
        })
    }
}

/// The arriving record met with this device's, or taken as it is.
fn meet(state: &mut Value, record: &Carried) -> Result<(), String> {
    let Some(mut existing) = pair(state, "records", &record.id).cloned() else {
        validate(&record.profile)?;
        let mut taken = json!({
            "profile": record.profile, "base": record.profile, "deleted": record.deleted,
            "dirty": false, "conflicts": {},
        });
        if !record.system_fields.is_null() {
            taken["systemFields"] = record.system_fields.clone();
        }
        set_pair(state, "records", &record.id, Some(taken));
        return Ok(());
    };
    let before = existing["profile"].clone();
    merge(&mut existing, &record.profile, record.deleted, &record.system_fields)?;
    let after = existing["profile"].clone();
    set_pair(state, "records", &record.id, Some(existing));
    super::identity::rebind(&before, &after, state);
    Ok(())
}

/// The host as it stands is the one approved: nothing further is asked
/// before connecting to a host this Apple ID already has.
fn trust(state: &mut Value, id: &str) {
    let Some(record) = pair(state, "records", id) else { return };
    let settled = record["conflicts"].as_object().is_none_or(|c| c.is_empty());
    if record["deleted"].as_bool() != Some(true) && settled {
        let approved = json!(security_digest(&record["profile"]));
        set_pair(state, "approvals", id, Some(approved));
    }
}
