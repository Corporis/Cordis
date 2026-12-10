//! Whether a host key is the one expected: the app's pins and the
//! system's `known_hosts`.
//!
//! The app's own pins are `known_hosts.json` beside the library
//! (`[{endpoint: "host:port", algorithm, fingerprint}]`).
//! `~/.ssh/known_hosts` is read, never written. Order: a system `@revoked`
//! line, then the app's pin, then the system file. A new key is a question;
//! so is a changed one, showing the key it replaces; a revoked one is
//! refused without one.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::sync::lock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Trusted,
    /// Refused, with the reason a person is shown.
    Changed(String),
    /// Another key than the one on record, `was` its fingerprint: the
    /// person compares the two and decides whether this one replaces it.
    KeyChanged {
        was: String,
    },
    Unknown,
}

pub const CHANGED_PIN: &str =
    "This host’s key has changed. Forget the old key in Settings to trust the new one.";
pub const REVOKED: &str = "This host’s key is revoked in known_hosts.";

pub fn pins_path() -> Option<PathBuf> {
    crate::storage::support_dir().map(|dir| dir.join("known_hosts.json"))
}

/// `~/.ssh/known_hosts`, while the home folder may be read.
pub fn system_path() -> Option<PathBuf> {
    crate::home::reachable().map(|home| home.join(".ssh").join("known_hosts"))
}

/// `host:port`, the port always written.
pub fn endpoint(host: &str, port: u16) -> String {
    format!("{host}:{port}")
}

/// `SHA256:` and unpadded base64 of the key blob, as OpenSSH prints it.
pub fn fingerprint(blob: &[u8]) -> String {
    format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(blob)))
}

/// Whether `published` — a fingerprint as a site's documentation prints
/// it, `SHA256:` and padding optional — names the key `fingerprint` does.
pub fn same_fingerprint(published: &str, fingerprint: &str) -> bool {
    let bare = |text: &str| {
        let text = text.trim();
        let text = text
            .get(..7)
            .filter(|head| head.eq_ignore_ascii_case("sha256:"))
            .map_or(text, |_| &text[7..]);
        text.trim().trim_end_matches('=').to_owned()
    };
    let published = bare(published);
    !published.is_empty() && published == bare(fingerprint)
}

/// The decision for a key, from the app's pins (`pins`, the JSON text) and
/// the system file (`system`, its text).
pub fn verdict(
    pins: &str,
    system: &str,
    host: &str,
    port: u16,
    algorithm: &str,
    print: &str,
) -> Verdict {
    let records = system_records(system, host, port);
    if records.iter().any(|record| record.revoked && record.fingerprint == print) {
        return Verdict::Changed(REVOKED.into());
    }
    let place = endpoint(host, port);
    if let Some(pin) = parse_pins(pins).into_iter().find(|pin| pin["endpoint"] == place) {
        return if pin["fingerprint"] == print && pin["algorithm"] == algorithm {
            Verdict::Trusted
        } else {
            Verdict::KeyChanged { was: pin["fingerprint"].as_str().unwrap_or_default().to_owned() }
        };
    }
    let known: Vec<&SystemRecord> = records.iter().filter(|record| !record.revoked).collect();
    if known.iter().any(|record| record.fingerprint == print) {
        Verdict::Trusted
    } else if let Some(record) = known.iter().find(|record| record.algorithm == algorithm) {
        Verdict::KeyChanged { was: record.fingerprint.clone() }
    } else {
        Verdict::Unknown
    }
}

/// The certificate authorities `system` trusts for this host
/// (`@cert-authority <patterns> <type> <key>`), as OpenSSH public key
/// lines, leaving out any key the file also lists as `@revoked`
/// (Decisions/0036).
pub fn authorities(system: &str, host: &str, port: u16) -> Vec<String> {
    let name = if port == 22 { host.to_owned() } else { format!("[{host}]:{port}") };
    let revoked: Vec<&str> = system
        .lines()
        .filter_map(|line| line.trim().strip_prefix("@revoked"))
        .filter_map(|rest| rest.split_whitespace().nth(2))
        .collect();
    system
        .lines()
        .filter_map(|line| line.trim().strip_prefix("@cert-authority"))
        .filter_map(|rest| {
            let mut parts = rest.split_whitespace();
            let (patterns, algorithm, key) = (parts.next()?, parts.next()?, parts.next()?);
            (names(patterns, &name) && !revoked.contains(&key))
                .then(|| format!("{algorithm} {key}"))
        })
        .collect()
}

/// For a key that is [`Verdict::Unknown`]: what the system file records for
/// this host under other algorithms, as a line for the Trust question. As
/// `ssh` does, a key of a type never seen is new, and said to be beside
/// "keys of different type already known for this host".
pub fn other_keys(system: &str, host: &str, port: u16, algorithm: &str) -> Option<String> {
    let mut others: Vec<String> = system_records(system, host, port)
        .into_iter()
        .filter(|record| !record.revoked && record.algorithm != algorithm)
        .map(|record| record.algorithm)
        .collect();
    others.sort();
    others.dedup();
    (!others.is_empty())
        .then(|| format!("known_hosts has another key for this host: {}.", others.join(", ")))
}

/// The pins with this one in place of any earlier pin for the endpoint,
/// written pretty, keys sorted.
pub fn remembered(pins: &str, host: &str, port: u16, algorithm: &str, print: &str) -> String {
    let place = endpoint(host, port);
    let mut list: Vec<Value> =
        parse_pins(pins).into_iter().filter(|pin| pin["endpoint"] != place).collect();
    list.push(json!({"algorithm": algorithm, "endpoint": place, "fingerprint": print}));
    list.sort_by(|a, b| a["endpoint"].as_str().cmp(&b["endpoint"].as_str()));
    serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into())
}

fn parse_pins(pins: &str) -> Vec<Value> {
    serde_json::from_str::<Vec<Value>>(pins).unwrap_or_default()
}

pub fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub endpoint: String,
    pub algorithm: String,
    pub fingerprint: String,
}

pub fn load_pins(path: &Path) -> io::Result<String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok("[]".into()),
        Err(error) => return Err(error),
    };
    serde_json::from_str::<Vec<Value>>(&text)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(text)
}

pub fn pins(text: &str) -> Vec<Pin> {
    parse_pins(text)
        .iter()
        .filter_map(|entry| {
            Some(Pin {
                endpoint: entry["endpoint"].as_str()?.into(),
                algorithm: entry["algorithm"].as_str()?.into(),
                fingerprint: entry["fingerprint"].as_str()?.into(),
            })
        })
        .collect()
}

/// After the user confirms, check again under the write lock. A concurrent
/// confirmation for a different key must not replace the first.
pub fn remember(
    path: &Path,
    host: &str,
    port: u16,
    algorithm: &str,
    fingerprint: &str,
) -> io::Result<()> {
    pin(path, host, port, algorithm, fingerprint, false)
}

/// Pins this key for the endpoint in place of the one there: what a person
/// chose after comparing a changed key with the one it replaces.
pub fn replace(
    path: &Path,
    host: &str,
    port: u16,
    algorithm: &str,
    fingerprint: &str,
) -> io::Result<()> {
    pin(path, host, port, algorithm, fingerprint, true)
}

fn pin(
    path: &Path,
    host: &str,
    port: u16,
    algorithm: &str,
    fingerprint: &str,
    replacing: bool,
) -> io::Result<()> {
    let _guard = lock(&PIN_WRITES);
    let text = load_pins(path)?;
    let target = endpoint(host, port);
    if let Some(old) = pins(&text).into_iter().find(|pin| pin.endpoint == target) {
        if old.algorithm == algorithm && old.fingerprint == fingerprint {
            return Ok(());
        }
        if !replacing {
            return Err(io::Error::other(CHANGED_PIN));
        }
    }
    write_pins(path, &remembered(&text, host, port, algorithm, fingerprint))
}

pub fn forget(path: &Path, pin: &Pin) -> io::Result<()> {
    let _guard = lock(&PIN_WRITES);
    let text = load_pins(path)?;
    let mut records = parse_pins(&text);
    let before = records.len();
    records.retain(|entry| {
        !(entry["endpoint"] == pin.endpoint
            && entry["algorithm"] == pin.algorithm
            && entry["fingerprint"] == pin.fingerprint)
    });
    if records.len() != before {
        write_pins(path, &serde_json::to_string_pretty(&records).map_err(io::Error::other)?)?;
    }
    Ok(())
}

static PIN_WRITES: Mutex<()> = Mutex::new(());

fn write_pins(path: &Path, text: &str) -> io::Result<()> {
    crate::storage::write_atomically(path, text.as_bytes())
}

struct SystemRecord {
    algorithm: String,
    fingerprint: String,
    revoked: bool,
}

/// The lines naming this host: `host` on port 22, `[host]:port` otherwise,
/// hashed `|1|salt|hash` entries, and `!` negations. `@cert-authority` is skipped.
fn system_records(text: &str, host: &str, port: u16) -> Vec<SystemRecord> {
    let name = if port == 22 { host.to_owned() } else { format!("[{host}]:{port}") };
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let mut parts = line.split_whitespace().peekable();
            let marker =
                parts.peek().filter(|part| part.starts_with('@')).map(|part| part.to_string());
            if marker.is_some() {
                parts.next();
            }
            if marker.as_deref() == Some("@cert-authority") {
                return None;
            }
            let (patterns, algorithm, key) = (parts.next()?, parts.next()?, parts.next()?);
            if !names(patterns, &name) {
                return None;
            }
            let blob = STANDARD.decode(key).ok()?;
            Some(SystemRecord {
                algorithm: algorithm.to_owned(),
                fingerprint: fingerprint(&blob),
                revoked: marker.as_deref() == Some("@revoked"),
            })
        })
        .collect()
}

fn names(patterns: &str, name: &str) -> bool {
    let mut matched = false;
    for pattern in patterns.split(',') {
        if let Some(negated) = pattern.strip_prefix('!') {
            if glob(negated, name) {
                return false;
            }
        } else if pattern.starts_with("|1|") {
            matched |= hashed(pattern, name);
        } else if glob(pattern, name) {
            matched = true;
        }
    }
    matched
}

fn hashed(pattern: &str, name: &str) -> bool {
    let mut fields = pattern.trim_start_matches("|1|").split('|');
    let (Some(salt), Some(hash)) = (fields.next(), fields.next()) else { return false };
    let (Ok(salt), Ok(hash)) = (STANDARD.decode(salt), STANDARD.decode(hash)) else { return false };
    let Ok(mut mac) = Hmac::<Sha1>::new_from_slice(&salt) else { return false };
    mac.update(name.as_bytes());
    mac.verify_slice(&hash).is_ok()
}

/// `*` and `?` wildcards, case-insensitive as OpenSSH matches host names.
fn glob(pattern: &str, name: &str) -> bool {
    fn walk(p: &[char], n: &[char]) -> bool {
        match (p.first(), n.first()) {
            (None, None) => true,
            (Some('*'), _) => walk(&p[1..], n) || (!n.is_empty() && walk(p, &n[1..])),
            (Some('?'), Some(_)) => walk(&p[1..], &n[1..]),
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b) && walk(&p[1..], &n[1..]),
            _ => false,
        }
    }
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    walk(&p, &n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorities_are_the_cert_authority_lines_naming_the_host_and_not_revoked() {
        let system = format!(
            "@cert-authority *.example ssh-ed25519 {KEY}\n\
             @cert-authority other.org ssh-rsa AAAAB3NzaC1yc2E\n\
             h.example ssh-ed25519 {KEY}\n"
        );
        assert_eq!(authorities(&system, "lab.example", 22), [format!("ssh-ed25519 {KEY}")]);
        assert!(authorities(&system, "lab.example", 2222).is_empty(), "[host]:port");
        assert!(authorities(&system, "lab.other", 22).is_empty());
        let revoked = format!("{system}@revoked * ssh-ed25519 {KEY}\n");
        assert!(authorities(&revoked, "lab.example", 22).is_empty());
    }

    #[test]
    fn confirming_a_stale_key_cannot_replace_a_newer_pin() {
        let dir = std::env::temp_dir().join(format!("cordis-pins-{}", uuid::Uuid::new_v4()));
        let path = dir.join("known_hosts.json");
        remember(&path, "server", 22, "ssh-ed25519", "SHA256:first").unwrap();
        let old = pins(&load_pins(&path).unwrap()).pop().unwrap();
        assert!(remember(&path, "server", 22, "ssh-ed25519", "SHA256:other").is_err());
        assert_eq!(pins(&load_pins(&path).unwrap()), std::slice::from_ref(&old));
        forget(&path, &old).unwrap();
        remember(&path, "server", 22, "ssh-ed25519", "SHA256:other").unwrap();
        forget(&path, &old).unwrap();
        assert_eq!(pins(&load_pins(&path).unwrap())[0].fingerprint, "SHA256:other");
        std::fs::write(&path, "broken JSON").unwrap();
        assert!(remember(&path, "server", 22, "ssh-ed25519", "SHA256:first").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken JSON");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_published_fingerprint_is_compared_as_sites_print_it() {
        let key = "SHA256:jS2Uw2Pj+LpBg7nf95M4x4P9lwUcS62ylTbhzR4IJKs";
        assert!(same_fingerprint(key, key));
        assert!(same_fingerprint(" jS2Uw2Pj+LpBg7nf95M4x4P9lwUcS62ylTbhzR4IJKs= ", key));
        assert!(same_fingerprint("sha256:jS2Uw2Pj+LpBg7nf95M4x4P9lwUcS62ylTbhzR4IJKs", key));
        assert!(!same_fingerprint("SHA256:js2uw2pj+lpbg7nf95m4x4p9lwucs62yltbhzr4ijks", key));
        assert!(!same_fingerprint("", key));
        assert!(!same_fingerprint("SHA256:", key));
    }

    #[test]
    fn a_changed_key_replaces_the_pin_only_when_chosen() {
        let dir = std::env::temp_dir().join(format!("cordis-pins-{}", uuid::Uuid::new_v4()));
        let path = dir.join("known_hosts.json");
        remember(&path, "server", 22, "ssh-ed25519", "SHA256:first").unwrap();
        replace(&path, "server", 22, "ssh-ed25519", "SHA256:second").unwrap();
        let now = pins(&load_pins(&path).unwrap());
        assert_eq!(now.len(), 1);
        assert_eq!(now[0].fingerprint, "SHA256:second");
        std::fs::write(&path, "broken JSON").unwrap();
        assert!(replace(&path, "server", 22, "ssh-ed25519", "SHA256:third").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken JSON");
        std::fs::remove_dir_all(dir).unwrap();
    }

    const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
    const OTHER: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIBtE4DtBWLk2l4Ny8FaypNsFNxrjE1j1N3bFvMVtVTXb";

    fn print(key: &str) -> String {
        fingerprint(&STANDARD.decode(key).unwrap())
    }

    #[test]
    fn a_pin_trusts_its_own_key_and_refuses_another() {
        let pins = remembered("[]", "h.example", 22, "ssh-ed25519", &print(KEY));
        assert_eq!(
            verdict(&pins, "", "h.example", 22, "ssh-ed25519", &print(KEY)),
            Verdict::Trusted
        );
        assert_eq!(
            verdict(&pins, "", "h.example", 22, "ssh-ed25519", &print(OTHER)),
            Verdict::KeyChanged { was: print(KEY) }
        );
        assert_eq!(
            verdict(&pins, "", "h.example", 2222, "ssh-ed25519", &print(OTHER)),
            Verdict::Unknown
        );
    }

    #[test]
    fn the_system_file_is_read_by_name_port_and_hash() {
        let system = format!("h.example ssh-ed25519 {KEY}\n[h.example]:2222 ssh-ed25519 {OTHER}\n");
        assert_eq!(
            verdict("[]", &system, "h.example", 22, "ssh-ed25519", &print(KEY)),
            Verdict::Trusted
        );
        assert_eq!(
            verdict("[]", &system, "H.EXAMPLE", 2222, "ssh-ed25519", &print(OTHER)),
            Verdict::Trusted
        );
        assert_eq!(
            verdict("[]", &system, "h.example", 22, "ssh-ed25519", &print(OTHER)),
            Verdict::KeyChanged { was: print(KEY) }
        );
        // `ssh-keygen -H` form of `h.example` with a fixed salt.
        let salt = [7u8; 20];
        let mut mac = Hmac::<Sha1>::new_from_slice(&salt).unwrap();
        mac.update(b"h.example");
        let hashed = format!(
            "|1|{}|{} ssh-ed25519 {KEY}",
            STANDARD.encode(salt),
            STANDARD.encode(mac.finalize().into_bytes())
        );
        assert_eq!(
            verdict("[]", &hashed, "h.example", 22, "ssh-ed25519", &print(KEY)),
            Verdict::Trusted
        );
        assert_eq!(
            verdict("[]", &hashed, "other.example", 22, "ssh-ed25519", &print(KEY)),
            Verdict::Unknown
        );
    }

    // Only an RSA key on record, and the server presents ed25519: still a
    // question, as for `ssh`, but one that says another key is on record.
    #[test]
    fn a_key_of_another_type_is_new_and_says_what_is_on_record() {
        const RSA: &str = "AAAAB3NzaC1yc2EAAAADAQABAAAAAQC7";
        let system = format!("h.example ssh-rsa {RSA}\nother.example ssh-rsa {RSA}\n");
        assert_eq!(
            verdict("[]", &system, "h.example", 22, "ssh-ed25519", &print(KEY)),
            Verdict::Unknown
        );
        assert_eq!(
            other_keys(&system, "h.example", 22, "ssh-ed25519").as_deref(),
            Some("known_hosts has another key for this host: ssh-rsa.")
        );
        assert_eq!(other_keys(&system, "new.example", 22, "ssh-ed25519"), None);
        assert_eq!(other_keys(&system, "h.example", 22, "ssh-rsa"), None);
        let revoked = format!("@revoked h.example ssh-rsa {RSA}\n");
        assert_eq!(other_keys(&revoked, "h.example", 22, "ssh-ed25519"), None);
    }

    #[test]
    fn revoked_and_negated_lines_count_against() {
        let revoked = format!("@revoked h.example ssh-ed25519 {KEY}\n");
        assert_eq!(
            verdict("[]", &revoked, "h.example", 22, "ssh-ed25519", &print(KEY)),
            Verdict::Changed(REVOKED.into())
        );
        let negated = format!("*.example,!h.example ssh-ed25519 {KEY}\n");
        assert_eq!(
            verdict("[]", &negated, "h.example", 22, "ssh-ed25519", &print(KEY)),
            Verdict::Unknown
        );
        assert_eq!(
            verdict("[]", &negated, "g.example", 22, "ssh-ed25519", &print(KEY)),
            Verdict::Trusted
        );
    }

    #[test]
    fn remembering_replaces_the_endpoint_and_keeps_the_mac_shape() {
        let pins = remembered("[]", "a", 22, "ssh-rsa", "SHA256:x");
        let pins = remembered(&pins, "a", 22, "ssh-ed25519", "SHA256:y");
        let list: Vec<Value> = serde_json::from_str(&pins).unwrap();
        assert_eq!(
            list,
            [json!({"algorithm": "ssh-ed25519", "endpoint": "a:22", "fingerprint": "SHA256:y"})]
        );
        // A file that escapes slashes reads the same.
        let mac = r#"[{"algorithm":"ssh-ed25519","endpoint":"a:22","fingerprint":"SHA256:a\/b"}]"#;
        assert_eq!(verdict(mac, "", "a", 22, "ssh-ed25519", "SHA256:a/b"), Verdict::Trusted);
    }
}
