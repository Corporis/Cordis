//! A host's private key, password and one-time-code seed travel with it:
//! sent with its record when they change here, kept when they arrive,
//! withdrawn everywhere when a person lets go of one. Each keychain item
//! stays on its device; the record carries the secret. Nothing here is
//! logged, and the library holds only digests.

use std::path::PathBuf;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::profile::{hex, name_based_uuid, remove, text};
use super::snapshot::{pair, set_pair};
use super::{Keychain, credential_label, synced_key_id};
use crate::hosts::Host;
use crate::totp::Totp;

/// The longest password taken from another device or a password manager.
pub const PASSWORD_LIMIT: usize = 4096;
/// The digest of a secret someone withdrew.
pub const CLEARED: &str = "cleared";

/// Where a shared password or seed is kept on every device: one item per
/// host, so a copy that arrives twice lands where the first did.
pub fn synced_password_id(host: &str) -> String {
    name_based_uuid(&format!("synced-password:{host}"))
}

pub fn synced_code_id(host: &str) -> String {
    name_based_uuid(&format!("synced-code:{host}"))
}

/// SHA-256 of a secret, as hex: what the library keeps in its place.
pub fn digest(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

/// PEM text of a private key, and not too long to be one.
pub fn looks_like_private_key(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.len() <= 64 * 1024
        && trimmed.contains("-----BEGIN ")
        && trimmed.contains("PRIVATE KEY")
        && trimmed.contains("-----END ")
}

/// The key this device logs in to `profile` with, when the other devices
/// should have it too: one in its keychain, or one a key file holds.
pub(super) fn private_key(
    state: &Value,
    profile: &Value,
    keychain: &dyn Keychain,
) -> Result<Option<String>, String> {
    let credential = text(&profile["authentication"]["primary"], "id");
    let Some(binding) = pair(state, "bindings", &credential) else { return Ok(None) };
    if let Some(secret) = binding["secretID"].as_str() {
        return Ok(keychain.credential(secret)?.filter(|pem| looks_like_private_key(pem)));
    }
    Ok(key_files(binding).into_iter().find_map(|path| {
        // A file that is gone or unreadable is not this device's to send;
        // a login with it says why it failed.
        std::fs::read_to_string(path).ok().filter(|pem| looks_like_private_key(pem))
    }))
}

fn key_files(binding: &Value) -> Vec<PathBuf> {
    let home = crate::home::folder().unwrap_or_default();
    match binding["keyPath"].as_str().map(str::trim).filter(|path| !path.is_empty()) {
        Some(path) => match path.strip_prefix("~/") {
            Some(rest) => vec![home.join(rest)],
            None => vec![PathBuf::from(path)],
        },
        None if binding["defaultKeys"].as_bool() == Some(true) => crate::hosts::default_keys(&home),
        None => Vec::new(),
    }
}

/// The password this device logs in to `host` with.
pub(super) fn password(
    state: &Value,
    host: &str,
    keychain: &dyn Keychain,
) -> Result<Option<String>, String> {
    let Some(item) = pair(state, "passwordBindings", host).and_then(Value::as_str) else {
        return Ok(None);
    };
    Ok(keychain.password(item)?.filter(|p| !p.is_empty() && p.len() <= PASSWORD_LIMIT))
}

/// The seed this device answers `profile`'s challenge with, as stored.
pub(super) fn code(
    state: &Value,
    profile: &Value,
    keychain: &dyn Keychain,
) -> Result<Option<String>, String> {
    let credential = text(&profile["authentication"]["otp"], "id");
    let Some(item) = pair(state, "bindings", &credential).and_then(|b| b["secretID"].as_str())
    else {
        return Ok(None);
    };
    Ok(keychain
        .credential(item)?
        .and_then(|text| Totp::stored(&text))
        .map(|seed| seed.stored_text()))
}

/// Whether this device holds a value it has not sent: one kept here since
/// the last value it sent or received. Such a value wins over what arrives.
fn unsent(current: Option<&str>, synced: &Value) -> bool {
    current.is_some_and(|current| synced.as_str() != Some(digest(current).as_str()))
}

/// The record `host` is, there and not deleted.
fn live(state: &Value, host: &str) -> Option<Value> {
    pair(state, "records", host).filter(|r| r["deleted"].as_bool() != Some(true)).cloned()
}

/// `""` withdraws the shared key; anything else is the key, kept unless
/// this device logs in with a file of its own — that file is what gets
/// sent, and a copy arriving back must not replace it.
pub(super) fn take_key(
    state: &mut Value,
    host: &str,
    key: &str,
    keychain: &dyn Keychain,
) -> Result<(), String> {
    let Some(mut record) = live(state, host) else { return Ok(()) };
    let credential = text(&record["profile"]["authentication"]["primary"], "id");
    let secret = synced_key_id(host);
    let binding = pair(state, "bindings", &credential).cloned();
    if key.trim().is_empty() {
        if binding.as_ref().is_some_and(|b| b["secretID"].as_str() == Some(secret.as_str())) {
            set_pair(state, "bindings", &credential, None);
        }
        remove(&mut record, "forgetSharedKey");
        record["syncedKeyDigest"] = json!(CLEARED);
        set_pair(state, "records", host, Some(record));
        return Ok(());
    }
    if !looks_like_private_key(key) {
        return Ok(());
    }
    record["syncedKeyDigest"] = json!(digest(key));
    remove(&mut record, "forgetSharedKey");
    let label = credential_label(record["profile"]["label"].as_str().unwrap_or_default());
    set_pair(state, "records", host, Some(record));
    if binding.as_ref().is_some_and(keeps_own_key_file) {
        return Ok(());
    }
    if keychain.credential(&secret)?.as_deref() != Some(key) {
        keychain.keep_credential(&secret, &label, key)?;
    }
    let mut bound = json!({"credentialID": credential, "secretID": secret});
    if let Some(public) = binding
        .filter(|b| b["secretID"].as_str() == Some(secret.as_str()))
        .and_then(|b| b.get("publicKey").cloned())
    {
        bound["publicKey"] = public;
    }
    set_pair(state, "bindings", &credential, Some(bound));
    Ok(())
}

fn keeps_own_key_file(binding: &Value) -> bool {
    binding["keyPath"].as_str().is_some_and(|path| !path.trim().is_empty())
        || binding["defaultKeys"].as_bool() == Some(true)
}

/// `""` withdraws the shared password; anything else is the host's
/// password now — unless this device kept a newer one it has not sent.
pub(super) fn take_password(
    state: &mut Value,
    host: &str,
    typed: &str,
    keychain: &dyn Keychain,
) -> Result<(), String> {
    let Some(mut record) = live(state, host) else { return Ok(()) };
    let current = password(state, host, keychain)?;
    if unsent(current.as_deref(), &record["syncedPasswordDigest"])
        && current.as_deref() != Some(typed)
    {
        return Ok(());
    }
    if typed.is_empty() {
        set_pair(state, "passwordBindings", host, None);
        remove(&mut record, "forgetSharedPassword");
        record["syncedPasswordDigest"] = json!(CLEARED);
        set_pair(state, "records", host, Some(record));
        return Ok(());
    }
    if typed.len() > PASSWORD_LIMIT {
        return Ok(());
    }
    record["syncedPasswordDigest"] = json!(digest(typed));
    remove(&mut record, "forgetSharedPassword");
    let address = address_of(&record["profile"]);
    set_pair(state, "records", host, Some(record));
    if current.as_deref() == Some(typed) {
        return Ok(());
    }
    let item = synced_password_id(host);
    keychain.remember(&item, &format!("Cordis — {address}"), typed)?;
    set_pair(state, "passwordBindings", host, Some(json!(item)));
    Ok(())
}

/// The same for a seed, which only a host that asks for a code has
/// anywhere to put. One that does not read as a seed is ignored.
pub(super) fn take_code(
    state: &mut Value,
    host: &str,
    sent: &str,
    keychain: &dyn Keychain,
) -> Result<(), String> {
    let Some(mut record) = live(state, host) else { return Ok(()) };
    let otp = record["profile"]["authentication"]["otp"].clone();
    let Some(credential) = otp["id"].as_str().map(str::to_owned) else { return Ok(()) };
    let current = code(state, &record["profile"], keychain)?;
    let seed = Totp::stored(sent).map(|seed| seed.stored_text());
    let arriving = seed.as_deref().unwrap_or(sent);
    if unsent(current.as_deref(), &record["syncedCodeDigest"])
        && current.as_deref() != Some(arriving)
    {
        return Ok(());
    }
    if sent.is_empty() {
        set_pair(state, "bindings", &credential, None);
        remove(&mut record, "forgetSharedCode");
        record["syncedCodeDigest"] = json!(CLEARED);
        set_pair(state, "records", host, Some(record));
        return Ok(());
    }
    let Some(seed) = seed else { return Ok(()) };
    record["syncedCodeDigest"] = json!(digest(&seed));
    remove(&mut record, "forgetSharedCode");
    let label = credential_label(&format!("{} OTP", text(&record["profile"], "label")));
    set_pair(state, "records", host, Some(record));
    if current.as_deref() == Some(seed.as_str()) {
        return Ok(());
    }
    let item = synced_code_id(host);
    keychain.keep_credential(&item, &label, &seed)?;
    set_pair(
        state,
        "bindings",
        &credential,
        Some(json!({"credentialID": credential, "secretID": item})),
    );
    Ok(())
}

/// `user@host`, with the port when it is not 22: a saved password's label.
pub(super) fn address_of(profile: &Value) -> String {
    Host {
        hostname: text(profile, "hostname"),
        username: text(profile, "username"),
        port: profile["port"].as_u64().and_then(|p| u16::try_from(p).ok()).unwrap_or(22),
        ..Host::local()
    }
    .address()
}
