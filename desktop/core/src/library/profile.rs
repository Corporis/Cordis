//! A host's profile as the Mac app shapes it: a new one, its validation and
//! digest, and the identifiers and dates written as Swift writes them.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::INVALID;

/// Seconds from 1970 to 2001: a Swift `Date` is encoded from the latter.
const SWIFT_EPOCH: f64 = 978_307_200.0;

/// A new host: how `ssh` would treat it — no extra confirmation,
/// no second factor — until someone says otherwise.
pub fn new_profile(
    id: &str,
    label: &str,
    hostname: &str,
    username: &str,
    port: u16,
    key: bool,
) -> Value {
    let identity = json!({"id": new_id(), "name": label});
    let primary = json!({
        "id": new_id(),
        "identityID": identity["id"],
        "purpose": if key { "ssh" } else { "password" },
        "portability": "deviceBound",
        "exportable": false,
    });
    json!({
        "id": id,
        "label": label,
        "hostname": hostname,
        "port": port,
        "username": username,
        "tags": [],
        "jumpHosts": [],
        "authentication": {
            "id": new_id(),
            "identity": identity,
            "primary": primary,
            "confirmation": "automatic",
            "otpPrompt": "Verification code:",
        },
        "modified": swift_now(),
    })
}

/// `SharedHostRecord(profile:)`: new, and so waiting to be uploaded.
pub fn shared_record(profile: &Value) -> Value {
    json!({"profile": profile, "deleted": false, "dirty": true, "conflicts": {}})
}

/// `HostProfile.validate`.
pub fn validate(profile: &Value) -> Result<(), String> {
    let field = |key: &str| profile[key].as_str().unwrap_or_default();
    let (hostname, username, label) = (field("hostname"), field("username"), field("label"));
    let authentication = &profile["authentication"];
    let primary = &authentication["primary"];
    let jumps: Vec<&Value> =
        profile["jumpHosts"].as_array().map(|j| j.iter().collect()).unwrap_or_default();
    let unique: BTreeSet<String> = jumps.iter().map(|j| j.to_string()).collect();
    // `TunnelRoute`: absent, or a bare hostname.
    let tunnel = match profile.get("tunnel") {
        None | Some(Value::Null) => true,
        Some(tunnel) => tunnel["hostname"].as_str().is_some_and(|name| {
            !name.is_empty() && !name.chars().any(|c| c.is_whitespace() || c == '/')
        }),
    };
    let valid = (!hostname.is_empty() || field("connectionMethod") == "tunnel")
        && tunnel
        && !username.is_empty()
        && profile["port"].as_u64().is_some_and(|p| (1..=65535).contains(&p))
        && !hostname.starts_with('-')
        && !username.starts_with('-')
        && !hostname.chars().any(char::is_whitespace)
        && !username.chars().any(char::is_whitespace)
        && !label.contains(['\n', '\r'])
        && !jumps.iter().any(|j| j.as_str() == Some(field("id")))
        && unique.len() == jumps.len()
        && primary["identityID"] == authentication["identity"]["id"]
        && matches!(primary["purpose"].as_str(), Some("ssh" | "password"))
        && (authentication.get("otp").is_none_or(Value::is_null)
            || authentication["otp"]["purpose"].as_str() == Some("totp"));
    if valid { Ok(()) } else { Err(INVALID.into()) }
}

/// `HostProfile.securityDigest`: endpoint, user, route and the whole
/// authentication policy, hashed as Swift's `JSONEncoder` writes them with
/// sorted keys. Cosmetic edits need no new approval.
pub fn security_digest(profile: &Value) -> String {
    let mut copy = profile.clone();
    copy["label"] = json!("");
    copy["tags"] = json!([]);
    remove(&mut copy, "modified");
    let mut text = String::new();
    canonical(&copy, &mut text);
    hex(&Sha256::digest(text.as_bytes()))
}

/// Swift's `JSONEncoder` with `.sortedKeys`: compact, keys in order, and
/// `/` escaped. Sorted here rather than trusted to the map, which another
/// crate in the build may have switched to insertion order.
pub(super) fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            out.push('{');
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                canonical(&Value::String(key.clone()), out);
                out.push(':');
                canonical(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        Value::String(_) => out.push_str(&value.to_string().replace('/', "\\/")),
        _ => out.push_str(&value.to_string()),
    }
}

/// `nameBasedUUID`: SHA-256 of the name, shaped as a version 5 UUID, so two
/// devices naming the same thing agree on it.
pub fn name_based_uuid(name: &str) -> String {
    let mut digest: [u8; 16] =
        Sha256::digest(name.as_bytes())[..16].try_into().expect("sixteen bytes");
    digest[6] = (digest[6] & 0x0F) | 0x50;
    digest[8] = (digest[8] & 0x3F) | 0x80;
    uuid::Uuid::from_bytes(digest).hyphenated().to_string().to_uppercase()
}

/// A fresh identifier, spelled as Swift's `uuidString`.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().hyphenated().to_string().to_uppercase()
}

/// Now, as a Swift `Date` encodes it.
pub fn swift_now() -> f64 {
    swift_date(std::time::SystemTime::now())
}

pub fn swift_date(time: std::time::SystemTime) -> f64 {
    let unix = time.duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    unix - SWIFT_EPOCH
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

pub(super) fn remove(value: &mut Value, key: &str) {
    if let Some(map) = value.as_object_mut() {
        map.remove(key);
    }
}

pub(super) fn primary_id(profile: &Value) -> Option<String> {
    profile["authentication"]["primary"]["id"].as_str().map(str::to_owned)
}
