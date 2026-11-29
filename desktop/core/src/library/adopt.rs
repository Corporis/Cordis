//! Two things the Apple services bring that are not iCloud records: this
//! device's trust in others (its identity, its paired devices), and what a
//! person chose from a password manager's export (Credential Exchange).

use serde_json::{Value, json};

use super::identity::left_over;
use super::profile::remove;
use super::shared::{PASSWORD_LIMIT, address_of, looks_like_private_key};
use super::snapshot::{pair, set_pair};
use super::{INVALID, Keychain, Library, NEEDS_REVIEW, credential_label, new_id, synced_key_id};
use crate::totp::Totp;

const ALREADY_IDENTIFIED: &str = "This device already has an identity.";
const NOT_A_KEY: &str = "This is not a private key.";
const NOT_A_SEED: &str = "This is not a one-time-code seed.";
const TOO_LONG: &str = "This password is longer than Tether keeps.";

impl Library {
    /// Device trust, written whole as Swift shaped it. A new identity
    /// arrives with its key material, kept here before it is pointed at.
    pub(super) fn set_trust(
        &mut self,
        change: &Value,
        keychain: &dyn Keychain,
    ) -> Result<(), String> {
        let trust = &change["trust"];
        let identity = change.get("identity").filter(|identity| !identity.is_null());
        let secret = match identity {
            Some(identity) => identity["secretID"].as_str().ok_or(INVALID)?.to_owned(),
            None => text_of(&self.snapshot["trust"]["secretID"]),
        };
        if !trust.is_object() || text_of(&trust["secretID"]) != secret {
            return Err(INVALID.into());
        }
        if let Some(identity) = identity {
            let material = identity["material"].as_str().ok_or(INVALID)?;
            keychain.keep_credential(&secret, &credential_label("Device identity"), material)?;
        }
        let set = self.update(keychain, false, |state| {
            let current = &state["trust"];
            if identity.is_some()
                && !current["local"].is_null()
                && text_of(&current["secretID"]) != secret
            {
                return Err(ALREADY_IDENTIFIED.into());
            }
            state["trust"] = trust.clone();
            Ok(())
        });
        set.map_err(|error| {
            let error = format!("Trusted devices could not be saved: {error}");
            match identity {
                // Not pointed at, so nobody's.
                Some(_) => left_over(error, keychain.forget_credential(&secret)),
                None => error,
            }
        })
    }

    /// What a person chose from an export, each on the host they chose it
    /// for. `Err` names every host something could not be kept for.
    pub(super) fn adopt_credentials(
        &mut self,
        items: &Value,
        keychain: &dyn Keychain,
    ) -> Result<(), String> {
        let items = items.as_array().ok_or(INVALID)?;
        let failures: Vec<String> = items
            .iter()
            .filter_map(|item| {
                let host = item["host"].as_str().unwrap_or_default();
                let name = self
                    .record(host)
                    .map(|r| r["profile"]["label"].as_str().unwrap_or(host).to_owned());
                let adopted = self.adopt_item(host, item, keychain);
                let name = name.unwrap_or_else(|| "A host no longer in the library".into());
                adopted.err().map(|error| format!("{name}: {error}"))
            })
            .collect();
        if failures.is_empty() { Ok(()) } else { Err(failures.join("\n")) }
    }

    fn adopt_item(
        &mut self,
        host: &str,
        item: &Value,
        keychain: &dyn Keychain,
    ) -> Result<(), String> {
        live(&self.snapshot, host)?;
        if let Some(password) = item["password"].as_str() {
            self.adopt_password(host, password, keychain)?;
        }
        if let Some(pem) = item["privateKey"].as_str() {
            self.adopt_key(host, pem, keychain)?;
        }
        match item["code"].as_str() {
            Some(code) => {
                let seed = Totp::stored(code).ok_or(NOT_A_SEED)?;
                self.set_otp(host, &seed.stored_text(), keychain)
            }
            None => Ok(()),
        }
    }

    fn adopt_password(
        &mut self,
        host: &str,
        password: &str,
        keychain: &dyn Keychain,
    ) -> Result<(), String> {
        if password.len() > PASSWORD_LIMIT {
            return Err(TOO_LONG.into());
        }
        let bound = pair(&self.snapshot, "passwordBindings", host).and_then(Value::as_str);
        let (item, new) = (bound.map_or_else(new_id, str::to_owned), bound.is_none());
        let address = address_of(&live(&self.snapshot, host)?["profile"]);
        keychain.remember(&item, &format!("Tether — {address}"), password)?;
        let kept = self.update(keychain, false, |state| {
            let mut record = live(state, host)?;
            remove(&mut record, "forgetSharedPassword");
            set_pair(state, "records", host, Some(record));
            set_pair(state, "passwordBindings", host, Some(json!(item)));
            Ok(())
        });
        match kept {
            Err(error) if new => Err(left_over(error, keychain.forget_password(&item))),
            kept => kept,
        }
    }

    fn adopt_key(&mut self, host: &str, pem: &str, keychain: &dyn Keychain) -> Result<(), String> {
        if !looks_like_private_key(pem) {
            return Err(NOT_A_KEY.into());
        }
        let secret = synced_key_id(host);
        let label = credential_label(
            live(&self.snapshot, host)?["profile"]["label"].as_str().unwrap_or(""),
        );
        keychain.keep_credential(&secret, &label, pem)?;
        self.update(keychain, false, |state| {
            let mut record = live(state, host)?;
            let credential = record["profile"]["authentication"]["primary"]["id"].clone();
            let id = credential.as_str().ok_or(INVALID)?.to_owned();
            set_pair(
                state,
                "bindings",
                &id,
                Some(json!({"credentialID": credential, "secretID": secret})),
            );
            record["dirty"] = json!(true);
            remove(&mut record, "syncedKeyDigest");
            remove(&mut record, "forgetSharedKey");
            set_pair(state, "records", host, Some(record));
            Ok(())
        })
    }
}

fn live(state: &Value, host: &str) -> Result<Value, String> {
    pair(state, "records", host)
        .filter(|record| record["deleted"].as_bool() != Some(true))
        .cloned()
        .ok_or_else(|| NEEDS_REVIEW.to_owned())
}

fn text_of(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}
