//! The library host a stanza already is, and the profile, password and key
//! a stanza gives a host.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::Importer;
use super::plan::{Face, Link};
use crate::hosts::Host;
use crate::library::{name_based_uuid, new_id, pair, pairs, set_pair};
use crate::ssh_config::Entry;

pub(super) struct Match {
    pub(super) id: String,
    pub(super) replacing: Option<String>,
    pub(super) deleted: bool,
    pub(super) record: Value,
}

impl Importer<'_> {
    pub(super) fn binding_of(&self, record: &Value) -> Option<Value> {
        let credential = record["profile"]["authentication"]["primary"]["id"].as_str()?;
        pair(self.library.snapshot(), "bindings", credential).cloned()
    }

    /// The library host this stanza already is: the link, a rename in the
    /// same file, or the same name.
    pub(super) fn matching(&self, entry: &Entry) -> Option<Match> {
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
    pub(super) fn differs(&self, entry: &Entry, record: &Value) -> bool {
        let face = Face::of_entry(entry, &self.default_user);
        let unsupported = self.unsupported(entry).map(|u| json!(u));
        let jumps: Vec<Value> = jump_ids(entry, &self.links())
            .unwrap_or_default()
            .into_iter()
            .map(Value::from)
            .collect();
        let had = record["profile"]["jumpHosts"].as_array().cloned().unwrap_or_default();
        if Face::of_profile(&record["profile"]) != face
            || record["profile"].get("unsupported").cloned() != unsupported
            || had != jumps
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
    pub(super) fn unsupported(&self, entry: &Entry) -> Option<Vec<String>> {
        unsupported(self.config.import_limitations(&entry.alias), entry, &self.links())
    }

    /// `HostStore.importedProfile`: every identifier from the stanza's name,
    /// so two machines adding the same stanza add the same host — unless that
    /// name belonged to a deleted host, whose tombstone it must not reuse.
    pub(super) fn imported_profile(&self, entry: &Entry) -> Value {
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
    pub(super) fn carry_password(&self, entry: &Entry, id: &str) -> Result<Option<String>, String> {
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
}

/// The library ids of the hosts `entry` is reached through, by the links
/// its hops' stanzas have. `None` while any hop is not a library host: a
/// route through it cannot be named yet (`HostStore+Import.jumpIDs`).
pub(super) fn jump_ids(entry: &Entry, links: &BTreeMap<String, Link>) -> Option<Vec<String>> {
    entry.jumps.iter().map(|alias| links.get(alias).map(|link| link.id.clone())).collect()
}

/// `limits`, and `proxyjump` with them when the entry's jumps cannot be
/// named: a host that cannot follow its route must not be dialled straight
/// to its address as though it had none.
pub(super) fn unsupported(
    mut limits: Vec<String>,
    entry: &Entry,
    links: &BTreeMap<String, Link>,
) -> Option<Vec<String>> {
    if jump_ids(entry, links).is_none() && !limits.iter().any(|l| l == "proxyjump") {
        limits.push("proxyjump".to_owned());
        limits.sort();
    }
    (!limits.is_empty()).then_some(limits)
}

pub(super) fn set_unsupported(profile: &mut Value, unsupported: &Option<Vec<String>>) {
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
pub(super) fn bind_key(entry: &Entry, profile: &Value, state: &mut Value) {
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
