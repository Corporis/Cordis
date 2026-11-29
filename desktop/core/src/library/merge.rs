//! Two devices' edits to one host, met (`SharedHostRecord.merge`): each
//! top-level field of the profile three ways, against the version both
//! started from. Fields are compared as the JSON they are, so one this
//! version does not know is merged like any other rather than dropped.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};

use super::INVALID;
use super::profile::{canonical, remove, validate};

/// Where a host is and what it is called settle by which edit came last.
/// How it authenticates never does: half of one policy and half of another
/// could let in a login nobody chose.
const SETTLED_BY_TIME: [&str; 6] = ["label", "hostname", "username", "port", "tags", "unsupported"];

/// The profile iCloud has, met with the record this device keeps.
pub(super) fn merge(
    record: &mut Value,
    remote: &Value,
    remote_deleted: bool,
    system_fields: &Value,
) -> Result<(), String> {
    if remote["id"] != record["profile"]["id"] {
        return Err(INVALID.into());
    }
    validate(remote)?;
    match system_fields {
        Value::Null => remove(record, "systemFields"),
        fields => record["systemFields"] = fields.clone(),
    }
    if record["deleted"].as_bool() == Some(true) || remote_deleted {
        // A tombstone is not brought back by an offline edit.
        record["deleted"] = json!(true);
        record["dirty"] = json!(!remote_deleted);
        record["base"] = remote.clone();
        record["conflicts"] = json!({});
        return Ok(());
    }
    let mut merged = record["profile"].as_object().cloned().unwrap_or_default();
    let mut conflicts = record["conflicts"].as_object().cloned().unwrap_or_default();
    meet(record, remote, &mut merged, &mut conflicts);
    // When it changed is not something two edits disagree about: the later.
    match [stamp(&record["profile"]), stamp(remote)].into_iter().flatten().reduce(f64::max) {
        Some(latest) => merged.insert("modified".into(), json!(latest)),
        None => merged.remove("modified"),
    };
    record["profile"] = Value::Object(merged);
    record["conflicts"] = Value::Object(conflicts);
    record["base"] = remote.clone();
    record["dirty"] = json!(record["profile"] != *remote);
    Ok(())
}

/// Each field three ways: one side's change is taken, the same change on
/// both is no conflict, and two different changes are one — unless the
/// field settles by which edit came last.
fn meet(
    record: &Value,
    remote: &Value,
    merged: &mut Map<String, Value>,
    conflicts: &mut Map<String, Value>,
) {
    let local = fields(&record["profile"]);
    let other = fields(remote);
    let ancestor = fields(&record["base"]);
    let newer = stamp(remote) > stamp(&record["profile"]);
    for key in local.keys().chain(other.keys()).collect::<BTreeSet<_>>() {
        let (mine, theirs, base) = (local.get(key), other.get(key), ancestor.get(key));
        if mine == theirs {
            conflicts.remove(key);
        } else if mine == base {
            take(merged, remote, key);
            conflicts.remove(key);
        } else if theirs != base {
            if SETTLED_BY_TIME.contains(&key.as_str()) {
                if newer {
                    take(merged, remote, key);
                }
                conflicts.remove(key);
            } else {
                conflicts.insert(key.clone(), conflict(mine, theirs));
            }
        }
    }
}

/// Each field but `modified`, as the JSON text it is; an absent or null
/// field is not there.
fn fields(profile: &Value) -> BTreeMap<String, String> {
    profile
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, value)| key.as_str() != "modified" && !value.is_null())
        .map(|(key, value)| {
            let mut text = String::new();
            canonical(value, &mut text);
            (key.clone(), text)
        })
        .collect()
}

fn stamp(profile: &Value) -> Option<f64> {
    profile["modified"].as_f64()
}

fn take(merged: &mut Map<String, Value>, remote: &Value, key: &str) {
    match remote.get(key).filter(|value| !value.is_null()) {
        Some(value) => merged.insert(key.to_owned(), value.clone()),
        None => merged.remove(key),
    };
}

/// `FieldConflict`: each side as base64 of its JSON text; absent where
/// that side removed the field.
fn conflict(local: Option<&String>, remote: Option<&String>) -> Value {
    let mut conflict = Map::new();
    for (side, text) in [("local", local), ("remote", remote)] {
        if let Some(text) = text {
            conflict.insert(side.into(), json!(STANDARD.encode(text)));
        }
    }
    Value::Object(conflict)
}
