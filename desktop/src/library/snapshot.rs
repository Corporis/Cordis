//! The `IdentitySnapshot` as JSON: its Swift dictionaries keyed by UUID,
//! pruning, the secrets it points at, and an empty one.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

/// One value of a Swift dictionary keyed by UUID: `[key, value, key, value, …]`.
pub fn pair<'a>(snapshot: &'a Value, field: &str, key: &str) -> Option<&'a Value> {
    let list = snapshot[field].as_array()?;
    list.chunks(2).find(|p| p[0].as_str() == Some(key)).and_then(|p| p.get(1))
}

/// Sets or removes one value of a Swift dictionary keyed by UUID.
pub fn set_pair(snapshot: &mut Value, field: &str, key: &str, value: Option<Value>) {
    let mut list: Vec<Value> = snapshot[field].as_array().cloned().unwrap_or_default();
    let at = list.chunks(2).position(|p| p[0].as_str() == Some(key));
    match (at, value) {
        (Some(index), Some(value)) => list[index * 2 + 1] = value,
        (Some(index), None) => {
            list.drain(index * 2..index * 2 + 2);
        }
        (None, Some(value)) => list.extend([json!(key), value]),
        (None, None) => {}
    }
    snapshot[field] = Value::Array(list);
}

/// Every `(key, value)` of a Swift dictionary keyed by UUID.
pub fn pairs(snapshot: &Value, field: &str) -> Vec<(String, Value)> {
    snapshot[field]
        .as_array()
        .map(|list| {
            list.chunks(2)
                .filter_map(|p| Some((p.first()?.as_str()?.to_owned(), p.get(1)?.clone())))
                .collect()
        })
        .unwrap_or_default()
}

/// `IdentitySnapshot.prune`: drops what this device kept for hosts deleted
/// here or elsewhere, or for credentials a host no longer names. A host
/// that vanished with an iCloud reset keeps its keys.
pub(super) fn prune(snapshot: &mut Value) {
    let records = pairs(snapshot, "records");
    let live: BTreeSet<String> = records
        .iter()
        .filter(|(_, r)| r["deleted"].as_bool() != Some(true))
        .map(|(id, _)| id.clone())
        .collect();
    let keeping: Vec<&(String, Value)> = records
        .iter()
        .filter(|(_, r)| {
            r["deleted"].as_bool() != Some(true) || r["vanished"].as_bool() == Some(true)
        })
        .collect();
    let credentials: BTreeSet<String> = keeping
        .iter()
        .flat_map(|(_, r)| {
            let authentication = &r["profile"]["authentication"];
            [&authentication["primary"]["id"], &authentication["otp"]["id"]]
                .into_iter()
                .filter_map(|id| id.as_str().map(str::to_owned))
        })
        .collect();
    let kept: BTreeSet<&String> = keeping.iter().map(|(id, _)| id).collect();
    let all: BTreeSet<&String> = records.iter().map(|(id, _)| id).collect();
    retain_pairs(snapshot, "bindings", |key, _| credentials.contains(key));
    retain_pairs(snapshot, "passwordBindings", |key, _| kept.contains(&key.to_owned()));
    retain_pairs(snapshot, "approvals", |key, _| live.contains(key));
    if let Some(aliases) = snapshot["adoptedAliases"].as_object_mut() {
        aliases.retain(|_, id| id.as_str().is_some_and(|id| live.contains(id)));
    }
    // A link to a deleted host is kept: it stops its stanza bringing it back.
    if let Some(imports) = snapshot["imports"].as_object_mut() {
        imports
            .retain(|_, link| link["id"].as_str().is_some_and(|id| all.contains(&id.to_owned())));
    }
}

fn retain_pairs(snapshot: &mut Value, field: &str, keep: impl Fn(&str, &Value) -> bool) {
    let Some(list) = snapshot[field].as_array() else { return };
    let kept: Vec<Value> = list
        .chunks(2)
        .filter(|p| p.len() == 2 && p[0].as_str().is_some_and(|k| keep(k, &p[1])))
        .flat_map(|p| p.iter().cloned())
        .collect();
    snapshot[field] = Value::Array(kept);
}

/// Keys and code seeds this library points at, and this device's approval identity.
pub(super) fn credential_secrets(snapshot: &Value) -> BTreeSet<String> {
    pairs(snapshot, "bindings")
        .iter()
        .filter_map(|(_, b)| b["secretID"].as_str().map(str::to_owned))
        .chain(snapshot["trust"]["secretID"].as_str().map(str::to_owned))
        .collect()
}

pub(super) fn password_secrets(snapshot: &Value) -> BTreeSet<String> {
    pairs(snapshot, "passwordBindings")
        .iter()
        .filter_map(|(_, p)| p.as_str().map(str::to_owned))
        .collect()
}

/// `IdentitySnapshot()`, as Swift encodes it.
pub(super) fn empty() -> Value {
    let mut trust = Map::new();
    trust.insert("peers".into(), json!([]));
    trust.insert("consumed".into(), json!([]));
    trust.insert("localRevoked".into(), json!(false));
    trust.insert("revocations".into(), json!([]));
    json!({
        "records": [], "bindings": [], "approvals": [], "passwordBindings": [],
        "adoptedAliases": {}, "trust": trust, "authorizations": [],
    })
}
