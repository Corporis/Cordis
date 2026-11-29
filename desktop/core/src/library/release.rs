//! Letting go of the keychain items a change left nothing pointing at.
//!
//! A deleted host takes its secrets with it. When the keychain refuses, or
//! another library that might use an item cannot be read, the items are
//! written down rather than forgotten about (`keychain-release`), the
//! failure is returned to be said, and every later change tries them again.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::snapshot::{credential_secrets, password_secrets};
use super::store::{read, write};
use super::{ACTIVE_ACCOUNT, Keychain};

/// The row that holds items still to let go of. Not a library.
pub(super) const RELEASING: &str = "keychain-release";

/// What is owed to the keychain: keys and seeds, and passwords.
#[derive(Clone, Default, PartialEq)]
struct Owed {
    credentials: BTreeSet<String>,
    passwords: BTreeSet<String>,
}

/// Forgets what `previous` pointed at and `current` does not, with what
/// earlier changes could not. `Err` says what is still kept, and why.
pub(super) fn let_go(
    db: &rusqlite::Connection,
    scope: &str,
    previous: &Value,
    current: &Value,
    keychain: &dyn Keychain,
) -> Result<(), String> {
    let before = pending(db)?;
    let mut owed = before.clone();
    owed.credentials.extend(credential_secrets(previous));
    owed.passwords.extend(password_secrets(previous));
    owed.credentials.retain(|id| !credential_secrets(current).contains(id));
    owed.passwords.retain(|id| !password_secrets(current).contains(id));
    if owed.credentials.is_empty() && owed.passwords.is_empty() {
        return record(db, &before, &owed);
    }
    let others = match libraries(db, scope) {
        Ok(others) => others,
        Err(error) => {
            record(db, &before, &owed)?;
            return Err(format!(
                "Another host library could not be read ({error}), so the secrets it might \
                 use are kept until it can."
            ));
        }
    };
    for library in &others {
        owed.credentials.retain(|id| !credential_secrets(library).contains(id));
        owed.passwords.retain(|id| !password_secrets(library).contains(id));
    }
    let refused = forget(&mut owed, keychain);
    record(db, &before, &owed)?;
    match refused {
        Some(error) => Err(format!(
            "{} secrets could not be removed from the keychain: {error}",
            owed.credentials.len() + owed.passwords.len()
        )),
        None => Ok(()),
    }
}

/// Forgets each on its own: one the keychain refuses is no reason to keep
/// the others. What is left in `owed` is what it refused; the first refusal
/// is returned.
fn forget(owed: &mut Owed, keychain: &dyn Keychain) -> Option<String> {
    let mut first = None;
    owed.credentials.retain(|id| match keychain.forget_credential(id) {
        Ok(()) => false,
        Err(error) => {
            first.get_or_insert(error);
            true
        }
    });
    owed.passwords.retain(|id| match keychain.forget_password(id) {
        Ok(()) => false,
        Err(error) => {
            first.get_or_insert(error);
            true
        }
    });
    first
}

fn pending(db: &rusqlite::Connection) -> Result<Owed, String> {
    let Some(row) = read(db, RELEASING)? else { return Ok(Owed::default()) };
    let ids = |key: &str| -> BTreeSet<String> {
        row[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    Ok(Owed { credentials: ids("credentials"), passwords: ids("passwords") })
}

/// Writes what is still owed, when that changed.
fn record(db: &rusqlite::Connection, before: &Owed, owed: &Owed) -> Result<(), String> {
    if before == owed {
        return Ok(());
    }
    let row = json!({"credentials": owed.credentials, "passwords": owed.passwords});
    write(db, RELEASING, &row)
}

/// Every library but `scope`'s: the rows that are neither the active
/// account's name nor what is owed to the keychain.
pub(super) fn libraries(db: &rusqlite::Connection, scope: &str) -> Result<Vec<Value>, String> {
    let mut statement = db.prepare("SELECT scope, value FROM state").map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)))
        .map_err(|e| e.to_string())?;
    let mut libraries = Vec::new();
    for row in rows {
        let (name, bytes) = row.map_err(|e| e.to_string())?;
        if ![ACTIVE_ACCOUNT, RELEASING, scope].contains(&name.as_str()) {
            let library = serde_json::from_slice(&bytes)
                .map_err(|error| format!("the library “{name}” is damaged: {error}"))?;
            libraries.push(library);
        }
    }
    Ok(libraries)
}
