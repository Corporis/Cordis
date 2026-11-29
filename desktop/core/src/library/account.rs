//! Which library is in use: the iCloud account signed in, or this device's
//! own while none is (`local`). Hosts kept while signed out join the first
//! account to sign in, moved rather than copied: a library left behind
//! would be handed to the next account as well.

use serde_json::{Value, json};

use super::profile::remove;
use super::snapshot::{empty, pair, pairs, set_pair};
use super::store::{connect, read, write};
use super::{ACTIVE_ACCOUNT, Keychain, Library};

/// The library kept while no iCloud account is signed in.
pub(super) const LOCAL: &str = "local";

impl Library {
    /// Makes `scope`'s library the one in use, and with `import_local` an
    /// iCloud account takes the hosts kept while signed out.
    pub(super) fn switch_account(
        &mut self,
        scope: &str,
        import_local: bool,
        keychain: &dyn Keychain,
    ) -> Result<(), String> {
        let account = scope.strip_prefix("icloud:");
        if scope != LOCAL && account.is_none_or(str::is_empty) {
            return Err(format!("“{scope}” is not an iCloud account."));
        }
        if scope != self.scope {
            let mut db = connect(&self.path)?;
            let transaction = db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|error| error.to_string())?;
            let snapshot = read(&transaction, scope)?.unwrap_or_else(empty);
            write(&transaction, ACTIVE_ACCOUNT, &json!(scope))?;
            transaction.commit().map_err(|error| error.to_string())?;
            self.scope = scope.to_owned();
            self.snapshot = snapshot;
            self.generation += 1;
        }
        if import_local && account.is_some() { self.import_local(keychain) } else { Ok(()) }
    }

    /// Moves the hosts the signed-out library kept into this one. Keychain
    /// items stay where they are, now pointed at from here.
    fn import_local(&mut self, keychain: &dyn Keychain) -> Result<(), String> {
        let Some(source) = read(&connect(&self.path)?, LOCAL)? else { return Ok(()) };
        if pairs(&source, "records").is_empty() {
            return Ok(());
        }
        self.update(keychain, false, |state| {
            adopt(state, &source);
            Ok(())
        })?;
        let mut emptied = source;
        for field in ["records", "bindings", "approvals", "passwordBindings"] {
            emptied[field] = json!([]);
        }
        remove(&mut emptied, "imports");
        write(&connect(&self.path)?, LOCAL, &emptied)
    }
}

/// Each live host of `source` this library does not have, new to iCloud,
/// with this device's approval, password and bindings for it.
fn adopt(state: &mut Value, source: &Value) {
    for (id, record) in pairs(source, "records") {
        if record["deleted"].as_bool() == Some(true) || pair(state, "records", &id).is_some() {
            continue;
        }
        let mut imported = record.clone();
        remove(&mut imported, "base");
        remove(&mut imported, "systemFields");
        imported["dirty"] = json!(true);
        set_pair(state, "records", &id, Some(imported));
        for field in ["approvals", "passwordBindings"] {
            set_pair(state, field, &id, pair(source, field, &id).cloned());
        }
        let authentication = &record["profile"]["authentication"];
        for credential in [&authentication["primary"]["id"], &authentication["otp"]["id"]] {
            if let Some(credential) = credential.as_str() {
                set_pair(
                    state,
                    "bindings",
                    credential,
                    pair(source, "bindings", credential).cloned(),
                );
            }
        }
    }
    let mut links = state["imports"].as_object().cloned().unwrap_or_default();
    for (alias, link) in source["imports"].as_object().into_iter().flatten() {
        if link["id"].as_str().is_some_and(|id| pair(state, "records", id).is_some()) {
            links.insert(alias.clone(), link.clone());
        }
    }
    state["imports"] = Value::Object(links);
}
