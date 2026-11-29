//! What the Apple services are handed (Decisions/0029): each host as a
//! device approval and a password manager's import need it, device trust
//! and the sync engine's state as they gave them, and the records waiting
//! to go up with the secrets they carry. Swift reads nothing else of the
//! library, and decodes none of its records.

use serde_json::{Value, json};

use super::profile::{security_digest, text};
use super::shared::{code, digest, password, private_key};
use super::snapshot::{empty, pair, pairs, set_pair};
use super::{Keychain, Library};

impl Library {
    /// The library as the Apple services see it. Signed in to iCloud, a
    /// host whose key, password or seed changed here since it was last
    /// sent is marked to go again first.
    pub fn view(&mut self, keychain: &dyn Keychain) -> Result<Value, String> {
        let signed_in = self.scope.starts_with("icloud:");
        if signed_in {
            self.mark_unsent(keychain)?;
        }
        let records = pairs(&self.snapshot, "records");
        let hosts: Vec<Value> = records
            .iter()
            .filter(|(_, record)| record["deleted"].as_bool() != Some(true))
            .map(|(id, record)| self.host_view(id, record))
            .collect();
        let mut outbox = Vec::new();
        for (id, record) in records.iter().filter(|(_, record)| waiting(record)) {
            if signed_in {
                outbox.push(self.outgoing(id, record, keychain)?);
            }
        }
        let conflicts = records.iter().filter(|(_, record)| !settled(record)).count();
        let mut view = json!({
            "scope": self.scope, "hosts": hosts, "outbox": outbox, "conflicts": conflicts,
            "trust": self.snapshot.get("trust").filter(|t| t.is_object()).cloned()
                .unwrap_or_else(|| empty()["trust"].clone()),
        });
        if let Some(state) = self.snapshot.get("syncState").filter(|state| state.is_string()) {
            view["syncState"] = state.clone();
        }
        Ok(view)
    }

    fn host_view(&self, id: &str, record: &Value) -> Value {
        let profile = &record["profile"];
        let authentication = &profile["authentication"];
        let digest = security_digest(profile);
        let approved = settled(record)
            && pair(&self.snapshot, "approvals", id).and_then(Value::as_str)
                == Some(digest.as_str());
        let primary = pair(&self.snapshot, "bindings", &text(&authentication["primary"], "id"));
        let otp_credential = authentication["otp"]["id"].as_str();
        let otp_secret = otp_credential
            .and_then(|credential| pair(&self.snapshot, "bindings", credential))
            .and_then(|binding| binding["secretID"].as_str());
        let mut hostname = text(profile, "hostname");
        if hostname.is_empty() && profile["connectionMethod"] == "tunnel" {
            hostname = text(&profile["tunnel"], "hostname");
        }
        let mut host = json!({
            "id": id, "label": text(profile, "label"), "hostname": hostname,
            "port": profile["port"].as_u64().filter(|p| (1..=65535).contains(p)).unwrap_or(22),
            "username": text(profile, "username"),
            "securityDigest": digest, "approved": approved,
            "password": pair(&self.snapshot, "passwordBindings", id).is_some(),
            "key": primary.is_some(), "code": otp_secret.is_some(),
        });
        for (field, value) in [
            ("otpCredential", otp_credential),
            ("otpSecret", otp_secret),
            ("approvalDevice", authentication["remoteApprovalDevice"].as_str()),
        ] {
            if let Some(value) = value {
                host[field] = json!(value);
            }
        }
        host
    }

    /// A record waiting to go up: its profile as the text the iCloud record
    /// carries, and each secret as it goes — `""` withdraws one.
    fn outgoing(&self, id: &str, record: &Value, keychain: &dyn Keychain) -> Result<Value, String> {
        let profile = &record["profile"];
        let mut outgoing = json!({
            "id": id, "profile": profile.to_string(),
            "deleted": record["deleted"].as_bool() == Some(true),
            "systemFields": record.get("systemFields").cloned().unwrap_or(Value::Null),
        });
        let secrets = [
            ("privateKey", "forgetSharedKey", private_key(&self.snapshot, profile, keychain)?),
            ("password", "forgetSharedPassword", password(&self.snapshot, id, keychain)?),
            ("code", "forgetSharedCode", code(&self.snapshot, profile, keychain)?),
        ];
        for (field, forget, secret) in secrets {
            if record[forget].as_bool() == Some(true) {
                outgoing[field] = json!("");
            } else if let Some(secret) = secret {
                outgoing[field] = json!(secret);
            }
        }
        Ok(outgoing)
    }

    /// Marks each settled host whose key, password or seed this device
    /// has not sent, or is still to withdraw. A library that has nothing
    /// new marks nothing and is not written.
    fn mark_unsent(&mut self, keychain: &dyn Keychain) -> Result<(), String> {
        let mut unsent = Vec::new();
        for (id, record) in pairs(&self.snapshot, "records") {
            if record["dirty"].as_bool() != Some(true)
                && live(&record)
                && self.unsent(&id, &record, keychain)?
            {
                unsent.push(id);
            }
        }
        if unsent.is_empty() {
            return Ok(());
        }
        self.update(keychain, true, |state| {
            for id in &unsent {
                if let Some(mut record) = pair(state, "records", id).cloned() {
                    record["dirty"] = json!(true);
                    set_pair(state, "records", id, Some(record));
                }
            }
            Ok(())
        })
    }

    fn unsent(&self, id: &str, record: &Value, keychain: &dyn Keychain) -> Result<bool, String> {
        let profile = &record["profile"];
        let differs = |secret: Option<String>, synced: &str| {
            secret.is_some_and(|secret| record[synced].as_str() != Some(digest(&secret).as_str()))
        };
        let withdrawing = ["forgetSharedPassword", "forgetSharedCode"]
            .iter()
            .any(|forget| record[*forget].as_bool() == Some(true));
        let key = record["forgetSharedKey"].as_bool() != Some(true)
            && differs(private_key(&self.snapshot, profile, keychain)?, "syncedKeyDigest");
        Ok(withdrawing
            || key
            || differs(password(&self.snapshot, id, keychain)?, "syncedPasswordDigest")
            || differs(code(&self.snapshot, profile, keychain)?, "syncedCodeDigest"))
    }
}

/// Dirty and with no conflict waiting on a person: what the sync sends.
fn waiting(record: &Value) -> bool {
    record["dirty"].as_bool() == Some(true) && settled(record)
}

fn settled(record: &Value) -> bool {
    record["conflicts"].as_object().is_none_or(|conflicts| conflicts.is_empty())
}

fn live(record: &Value) -> bool {
    record["deleted"].as_bool() != Some(true) && settled(record)
}
