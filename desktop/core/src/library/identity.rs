//! What Settings ▸ Identities changes on a host besides its editor: a key
//! made here, a one-time-code seed, the device that answers for its codes,
//! and a conflict two devices left — each through
//! [`Library::update`], so what a change lets go of leaves the keychain.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::profile::{name_based_uuid, new_id, remove, security_digest, swift_now, validate};
use super::snapshot::{pair, pairs, set_pair};
use super::{DELETED, Keychain, Library, NEEDS_REVIEW, keygen};
use crate::hosts::Host;

pub const MISSING: &str = "This host is no longer in the library.";

/// One field two devices changed apart (`FieldConflict`), each side as the
/// JSON text it holds; `None` where that side removed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub field: String,
    pub local: Option<String>,
    pub remote: Option<String>,
}

/// Where a host's shared key is kept on every device (`syncedKeyID`): one
/// item per host, so a key that arrives twice lands where the first did.
pub fn synced_key_id(host: &str) -> String {
    name_based_uuid(&format!("synced-key:{host}"))
}

/// The keychain label of a key or seed (`DeviceCredentialStore.write`).
pub fn credential_label(name: &str) -> String {
    format!("Cordis — credential@{name}")
}

/// The record `host` is, ready to change: there, and not deleted.
fn live_record(state: &Value, host: &str) -> Result<Value, String> {
    let record = pair(state, "records", host).cloned().ok_or(MISSING)?;
    if record["deleted"].as_bool() == Some(true) {
        return Err(DELETED.into());
    }
    Ok(record)
}

/// As [`live_record`], and with no conflict waiting to be settled.
fn settled_record(state: &Value, host: &str) -> Result<Value, String> {
    let record = live_record(state, host)?;
    if record["conflicts"].as_object().is_some_and(|c| !c.is_empty()) {
        return Err(NEEDS_REVIEW.into());
    }
    Ok(record)
}

impl Library {
    /// This device's binding for the host's primary credential.
    fn primary_binding(&self, host: &str) -> Option<&Value> {
        let record = self.record(host)?;
        let credential = record["profile"]["authentication"]["primary"]["id"].as_str()?;
        pair(&self.snapshot, "bindings", credential)
    }

    /// Whether this device logs in to `host` some way of its own: a key,
    /// a key file, or the default keys. Without one, Create SSH Key.
    pub fn has_key_binding(&self, host: &str) -> bool {
        self.primary_binding(host).is_some()
    }

    /// The public half of a key made here, to put on the server.
    pub fn public_key(&self, host: &str) -> Option<String> {
        self.primary_binding(host)?["publicKey"].as_str().map(str::to_owned)
    }

    /// Hosts this device has no key for (`SyncSettings`' SSH Keys).
    pub fn keyless_hosts(&self) -> Vec<Host> {
        self.hosts()
            .into_iter()
            .filter(|h| h.key_secret.is_none() && h.key_path.is_none() && !h.default_keys)
            .collect()
    }

    /// Create SSH Key: one key, this device's, that the next sync
    /// gives the others. It logs in once the server has its public half,
    /// which is returned. A key the library could not take is not kept.
    pub fn generate_key(&mut self, host: &str, keychain: &dyn Keychain) -> Result<String, String> {
        let record = live_record(&self.snapshot, host).map_err(|_| NEEDS_REVIEW.to_owned())?;
        let secret = synced_key_id(host);
        let key = keygen::generate(&secret)?;
        let label = credential_label(record["profile"]["label"].as_str().unwrap_or_default());
        keychain.keep_credential(&secret, &label, &key.private_pem)?;
        let public = key.public.clone();
        let bound = self.update(keychain, false, |state| {
            let mut record = live_record(state, host).map_err(|_| NEEDS_REVIEW.to_owned())?;
            let credential = record["profile"]["authentication"]["primary"]["id"].clone();
            let id = credential.as_str().ok_or(NEEDS_REVIEW)?.to_owned();
            let binding =
                json!({"credentialID": credential, "secretID": secret, "publicKey": public});
            set_pair(state, "bindings", &id, Some(binding));
            record["dirty"] = json!(true);
            remove(&mut record, "syncedKeyDigest");
            remove(&mut record, "forgetSharedKey");
            set_pair(state, "records", host, Some(record));
            Ok(())
        });
        bound.map_err(|error| left_over(error, keychain.forget_credential(&secret)))?;
        Ok(key.public)
    }

    /// Save Secret: `stored` is the seed as the keychain keeps it
    /// (`Totp::stored_text`). The host asks for a code from here on.
    pub fn set_otp(
        &mut self,
        host: &str,
        stored: &str,
        keychain: &dyn Keychain,
    ) -> Result<(), String> {
        let record = settled_record(&self.snapshot, host)?;
        let mut profile = record["profile"].clone();
        let authentication = &profile["authentication"];
        let descriptor = match authentication.get("otp").filter(|otp| otp.is_object()) {
            Some(otp) => otp.clone(),
            None => json!({
                "id": name_based_uuid(&format!("totp:{host}")),
                "identityID": authentication["identity"]["id"],
                "purpose": "totp",
                "portability": "deviceBound",
                "exportable": false,
            }),
        };
        let credential = descriptor["id"].as_str().ok_or(super::INVALID)?.to_owned();
        profile["authentication"]["otp"] = descriptor;
        validate(&profile)?;
        let secret = new_id();
        let label = credential_label(&format!("{} OTP", profile["label"].as_str().unwrap_or("")));
        keychain.keep_credential(&secret, &label, stored)?;
        let changed = self.update(keychain, false, |state| {
            let mut record = settled_record(state, host)?;
            record["profile"] = profile.clone();
            record["dirty"] = json!(true);
            remove(&mut record, "forgetSharedCode");
            set_pair(state, "records", host, Some(record));
            let binding = json!({"credentialID": credential, "secretID": secret});
            set_pair(state, "bindings", &credential, Some(binding));
            set_pair(state, "approvals", host, Some(json!(security_digest(&profile))));
            Ok(())
        });
        changed.map_err(|error| left_over(error, keychain.forget_credential(&secret)))
    }

    /// Paired devices that have not been revoked, by name: who can answer
    /// for a host's codes.
    pub fn trusted_devices(&self) -> Vec<(String, String)> {
        let mut devices: Vec<(String, String)> = pairs(&self.snapshot["trust"], "peers")
            .into_iter()
            .filter(|(_, peer)| peer["revoked"].as_bool() != Some(true))
            .map(|(id, peer)| (id, peer["card"]["name"].as_str().unwrap_or_default().to_owned()))
            .collect();
        devices.sort_by(|a, b| a.1.cmp(&b.1));
        devices
    }

    /// The device that answers for `host`'s codes; `None` is this one.
    pub fn approval_device(&self, host: &str) -> Option<String> {
        let record = self.record(host)?;
        record["profile"]["authentication"]["remoteApprovalDevice"].as_str().map(str::to_owned)
    }

    /// The MFA Device picker: `None` is this device.
    pub fn set_approval_device(
        &mut self,
        host: &str,
        device: Option<&str>,
        keychain: &dyn Keychain,
    ) -> Result<(), String> {
        self.update(keychain, true, |state| {
            let mut record = settled_record(state, host)?;
            let mut profile = record["profile"].clone();
            match device {
                Some(device) => {
                    profile["authentication"]["remoteApprovalDevice"] = json!(device);
                }
                None => remove(&mut profile["authentication"], "remoteApprovalDevice"),
            }
            if profile == record["profile"] {
                return Ok(());
            }
            profile["modified"] = json!(swift_now());
            validate(&profile)?;
            set_pair(state, "approvals", host, Some(json!(security_digest(&profile))));
            record["profile"] = profile;
            record["dirty"] = json!(true);
            set_pair(state, "records", host, Some(record));
            Ok(())
        })
    }

    /// What two devices changed apart on `host`, field by field.
    pub fn conflicts(&self, host: &str) -> Vec<Conflict> {
        let Some(map) = self.record(host).and_then(|r| r["conflicts"].as_object()) else {
            return Vec::new();
        };
        let side = |value: &Value| -> Option<String> {
            let bytes = STANDARD.decode(value.as_str()?).ok()?;
            Some(String::from_utf8_lossy(&bytes).into_owned())
        };
        let mut conflicts: Vec<Conflict> = map
            .iter()
            .map(|(field, c)| Conflict {
                field: field.clone(),
                local: side(&c["local"]),
                remote: side(&c["remote"]),
            })
            .collect();
        conflicts.sort_by(|a, b| a.field.cmp(&b.field));
        conflicts
    }

    /// Keep This Device's Changes, or Use iCloud
    /// Changes. The host is trusted again as it now stands, and a key or
    /// seed bound under the other side's identifiers follows it.
    pub fn resolve(
        &mut self,
        host: &str,
        use_remote: bool,
        keychain: &dyn Keychain,
    ) -> Result<(), String> {
        self.update(keychain, false, |state| {
            let mut record = live_record(state, host)?;
            let before = record["profile"].clone();
            let after = resolved(&record, use_remote)?;
            record["profile"] = after.clone();
            record["conflicts"] = json!({});
            record["dirty"] = json!(true);
            set_pair(state, "records", host, Some(record));
            rebind(&before, &after, state);
            set_pair(state, "approvals", host, Some(json!(security_digest(&after))));
            Ok(())
        })
    }
}

/// A change failed after a secret was kept for it: nothing points at the
/// item, so it was let go of — or the failure says it is still there.
pub(super) fn left_over(error: String, forgotten: Result<(), String>) -> String {
    match forgotten {
        Ok(()) => error,
        Err(kept) => format!("{error} What was made for it is still in the keychain: {kept}"),
    }
}

/// The profile with each conflicting field taken from one side
/// (`SharedHostRecord.resolve`), checked again.
fn resolved(record: &Value, use_remote: bool) -> Result<Value, String> {
    let mut profile = record["profile"].clone();
    let side = if use_remote { "remote" } else { "local" };
    for (field, conflict) in record["conflicts"].as_object().into_iter().flatten() {
        match conflict[side].as_str() {
            Some(encoded) => {
                let bytes = STANDARD.decode(encoded).map_err(|_| super::INVALID.to_owned())?;
                profile[field] =
                    serde_json::from_slice(&bytes).map_err(|_| super::INVALID.to_owned())?;
            }
            None => remove(&mut profile, field),
        }
    }
    validate(&profile)?;
    Ok(profile)
}

/// A binding follows its credential to a new identifier: another device's
/// settings can name the same key or seed differently.
pub(super) fn rebind(old: &Value, new: &Value, state: &mut Value) {
    let id = |profile: &Value, which: &str| {
        profile["authentication"][which]["id"].as_str().map(str::to_owned)
    };
    for which in ["primary", "otp"] {
        let (Some(from), Some(to)) = (id(old, which), id(new, which)) else { continue };
        if from == to || pair(state, "bindings", &to).is_some() {
            continue;
        }
        let Some(mut binding) = pair(state, "bindings", &from).cloned() else { continue };
        binding["credentialID"] = json!(to);
        set_pair(state, "bindings", &from, None);
        set_pair(state, "bindings", &to, Some(binding));
    }
}
