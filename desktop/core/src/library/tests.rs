use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde_json::json;
use sha2::{Digest, Sha256};

use super::profile::{canonical, hex, remove};
use super::*;

/// A keychain in memory.
#[derive(Default)]
pub struct Memory {
    pub passwords: RefCell<BTreeMap<String, String>>,
    pub credentials: RefCell<BTreeSet<String>>,
    /// What `keep_credential` was given, by item.
    pub kept: RefCell<BTreeMap<String, String>>,
    /// Set to make every removal fail, as a locked keychain does.
    pub refusing: Cell<bool>,
}

impl Memory {
    fn refuse(&self) -> Result<(), String> {
        if self.refusing.get() { Err("The keychain refused.".into()) } else { Ok(()) }
    }
}

impl Keychain for Memory {
    fn password(&self, id: &str) -> Result<Option<String>, String> {
        Ok(self.passwords.borrow().get(id).cloned())
    }
    fn remember(&self, id: &str, _label: &str, password: &str) -> Result<(), String> {
        self.passwords.borrow_mut().insert(id.into(), password.into());
        Ok(())
    }
    fn forget_password(&self, id: &str) -> Result<(), String> {
        self.refuse()?;
        self.passwords.borrow_mut().remove(id);
        Ok(())
    }
    fn forget_credential(&self, id: &str) -> Result<(), String> {
        self.refuse()?;
        self.credentials.borrow_mut().remove(id);
        self.kept.borrow_mut().remove(id);
        Ok(())
    }
    fn credential(&self, id: &str) -> Result<Option<String>, String> {
        Ok(self.kept.borrow().get(id).cloned())
    }
    fn keep_credential(&self, id: &str, _label: &str, value: &str) -> Result<(), String> {
        self.credentials.borrow_mut().insert(id.into());
        self.kept.borrow_mut().insert(id.into(), value.into());
        Ok(())
    }
}

pub fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tether-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("identity.sqlite")
}

pub(crate) fn edit(label: &str, key: KeyChoice, password: Option<&str>) -> HostEdit {
    HostEdit {
        id: None,
        original: None,
        label: label.into(),
        hostname: " w.example ".into(),
        username: "ada".into(),
        port: 22,
        key,
        password: password.map(str::to_owned),
        identity: None,
        confirmation: None,
        otp_prompt: None,
        method: None,
        jumps: None,
        tunnel: None,
    }
}

/// What the editor saves can be printed; the password typed cannot.
#[test]
fn an_edit_prints_without_its_password() {
    let printed = format!("{:?}", edit("web", KeyChoice::None, Some("hunter2")));
    assert!(!printed.contains("hunter2"), "{printed}");
    assert!(printed.contains("web"), "{printed}");
}

#[test]
fn a_new_host_is_saved_dirty_approved_and_read_back() {
    let path = scratch("library-new");
    let keychain = Memory::default();
    let mut library = Library::open(&path).unwrap();
    let id = library
        .save(&edit("web", KeyChoice::File("~/.ssh/work".into()), Some("pw")), &keychain)
        .unwrap();
    let reopened = Library::open(&path).unwrap();
    let record = reopened.record(&id).unwrap();
    assert_eq!(record["dirty"], json!(true));
    assert_eq!(record["profile"]["hostname"], json!("w.example"));
    assert_eq!(record["profile"]["authentication"]["primary"]["purpose"], json!("ssh"));
    let digest = pair(reopened.snapshot(), "approvals", &id).unwrap();
    assert_eq!(digest, &json!(security_digest(&record["profile"])));
    let host = reopened.hosts().into_iter().find(|h| h.id == id).unwrap();
    assert_eq!(host.key_path.as_deref(), Some("~/.ssh/work"));
    assert_eq!(keychain.password(&host.password_id).unwrap().as_deref(), Some("pw"));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn a_stale_writer_cannot_replace_a_newer_commit() {
    let path = scratch("library-shared");
    let keychain = Memory::default();
    let mut first = Library::open(&path).unwrap();
    let mut stale = Library::open(&path).unwrap();
    let id = first.save(&edit("Newer host", KeyChoice::None, None), &keychain).unwrap();
    assert!(stale.update(&keychain, false, |_| Ok(())).is_err());
    assert!(Library::open(&path).unwrap().record(&id).is_some());
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn a_host_changed_while_open_is_not_overwritten() {
    let path = scratch("library-stale");
    let keychain = Memory::default();
    let mut library = Library::open(&path).unwrap();
    let id = library.save(&edit("web", KeyChoice::Default, None), &keychain).unwrap();
    let opened = library.original(&id);
    let mut first = edit("renamed", KeyChoice::Default, None);
    first.id = Some(id.clone());
    first.original = opened.clone();
    library.save(&first, &keychain).unwrap();
    let mut second = edit("again", KeyChoice::Default, None);
    second.id = Some(id.clone());
    second.original = opened;
    assert_eq!(library.save(&second, &keychain), Err(CHANGED_WHILE_OPEN.into()));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn a_kept_password_is_saved_over_the_host_as_it_stands() {
    let path = scratch("library-keep");
    let keychain = Memory::default();
    let mut library = Library::open(&path).unwrap();
    let id =
        library.save(&edit("web", KeyChoice::File("~/.ssh/work".into()), None), &keychain).unwrap();
    let mut keep = library.edit_of(&id).unwrap();
    assert_eq!(keep.key, KeyChoice::File("~/.ssh/work".into()));
    keep.password = Some("typed".into());
    library.save(&keep, &keychain).unwrap();
    let host = library.hosts().into_iter().next().unwrap();
    assert_ne!(host.password_id, id, "a binding of its own, as the Mac app makes");
    assert_eq!(keychain.password(&host.password_id).unwrap().as_deref(), Some("typed"));
    assert_eq!(host.key_path.as_deref(), Some("~/.ssh/work"));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn deleting_a_host_lets_go_of_its_password_and_key() {
    let path = scratch("library-delete");
    let keychain = Memory::default();
    keychain.credentials.borrow_mut().insert("SECRET".into());
    let mut library = Library::open(&path).unwrap();
    let id = library
        .save(&edit("web", KeyChoice::Keychain("SECRET".into()), Some("pw")), &keychain)
        .unwrap();
    assert_eq!(keychain.passwords.borrow().len(), 1);
    library.delete(&id, &keychain).unwrap();
    assert!(keychain.passwords.borrow().is_empty());
    assert!(keychain.credentials.borrow().is_empty());
    assert!(library.hosts().is_empty());
    assert_eq!(library.record(&id).unwrap()["deleted"], json!(true));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// A keychain that will not let go is said, not left in a page note the
/// next save erases, and the secrets go with the next change that can.
#[test]
fn a_refused_release_is_reported_and_tried_again() {
    let path = scratch("library-refused");
    let keychain = Memory::default();
    keychain.credentials.borrow_mut().insert("SECRET".into());
    let mut library = Library::open(&path).unwrap();
    let id = library
        .save(&edit("web", KeyChoice::Keychain("SECRET".into()), Some("pw")), &keychain)
        .unwrap();
    keychain.refusing.set(true);
    library.delete(&id, &keychain).unwrap();
    let problem = library.take_release_problem().expect("the refusal is reported");
    assert!(problem.contains("The keychain refused."), "{problem}");
    assert_eq!(library.take_release_problem(), None, "reported once");
    assert_eq!(keychain.passwords.borrow().len(), 1);

    keychain.refusing.set(false);
    let mut reopened = Library::open(&path).unwrap();
    reopened.save(&edit("other", KeyChoice::None, None), &keychain).unwrap();
    assert!(keychain.passwords.borrow().is_empty());
    assert!(keychain.credentials.borrow().is_empty());
    assert_eq!(reopened.take_release_problem(), None);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// Another library that cannot be read might be the one using a secret:
/// it is kept, and that is said rather than decided quietly.
#[test]
fn an_unreadable_library_keeps_the_secrets_and_says_so() {
    let path = scratch("library-unreadable");
    let keychain = Memory::default();
    keychain.credentials.borrow_mut().insert("SECRET".into());
    let mut library = Library::open(&path).unwrap();
    let id =
        library.save(&edit("web", KeyChoice::Keychain("SECRET".into()), None), &keychain).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("INSERT INTO state(scope, value) VALUES('icloud:B', x'7b')", []).unwrap();
    library.delete(&id, &keychain).unwrap();
    assert!(library.take_release_problem().is_some());
    assert!(keychain.credentials.borrow().contains("SECRET"));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn letting_go_of_a_saved_password_withdraws_it_everywhere() {
    let path = scratch("library-forget");
    let keychain = Memory::default();
    let mut library = Library::open(&path).unwrap();
    let id = library.save(&edit("web", KeyChoice::None, Some("pw")), &keychain).unwrap();
    let mut forget = edit("web", KeyChoice::None, Some(""));
    forget.id = Some(id.clone());
    forget.original = library.original(&id);
    library.save(&forget, &keychain).unwrap();
    assert!(keychain.passwords.borrow().is_empty());
    assert_eq!(library.record(&id).unwrap()["forgetSharedPassword"], json!(true));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn digests_and_names_match_swift() {
    // `nameBasedUUID("host:lab")`, as the Mac app computes it.
    assert_eq!(name_based_uuid("host:lab"), "4327C403-623F-501E-9AA7-49BFB1F52E09");
    let profile = json!({"id": "A", "label": "x", "hostname": "h/1", "port": 22, "tags": ["t"], "modified": 1.5});
    let mut text = String::new();
    let mut copy = profile.clone();
    copy["label"] = json!("");
    copy["tags"] = json!([]);
    remove(&mut copy, "modified");
    canonical(&copy, &mut text);
    assert_eq!(text, r#"{"hostname":"h\/1","id":"A","label":"","port":22,"tags":[]}"#);
    assert_eq!(security_digest(&profile), hex(&Sha256::digest(text.as_bytes())));
}

#[test]
fn the_editor_saves_the_route_and_a_new_tunnel_name_drops_the_old_ids() {
    let path = scratch("library-route");
    let keychain = Memory::default();
    let mut library = Library::open(&path).unwrap();
    let bastion = library.save(&edit("bastion", KeyChoice::None, None), &keychain).unwrap();
    let id = library.save(&edit("box", KeyChoice::None, None), &keychain).unwrap();

    let mut routed = library.edit_of(&id).unwrap();
    assert_eq!((routed.jumps.clone(), routed.tunnel.clone()), (Some(vec![]), Some(String::new())));
    routed.method = Some(crate::hosts::ConnectionMethod::Tunnel);
    routed.jumps = Some(vec![bastion.clone()]);
    routed.tunnel = Some(" box.tunnel.example ".into());
    library.save(&routed, &keychain).unwrap();
    let profile = library.record(&id).unwrap()["profile"].clone();
    assert_eq!(profile["jumpHosts"], json!([bastion]));
    assert_eq!(profile["connectionMethod"], "tunnel");
    let saved = Library::open(&path).unwrap().hosts().into_iter().find(|h| h.id == id).unwrap();
    assert_eq!(saved.method, routed.method);
    assert!(!saved.allows_master());
    assert_eq!(profile["tunnel"], json!({"hostname": "box.tunnel.example"}));
    let approval = pair(library.snapshot(), "approvals", &id).cloned();
    assert_eq!(approval, Some(json!(security_digest(&profile))));

    // Set up elsewhere with its identifiers; the same name keeps them.
    library
        .update(&keychain, false, |state| {
            let mut record = pair(state, "records", &id).cloned().unwrap();
            record["profile"]["tunnel"]["tunnelID"] = json!("t-1");
            set_pair(state, "records", &id, Some(record));
            Ok(())
        })
        .unwrap();
    let mut same = library.edit_of(&id).unwrap();
    same.label = "renamed".into();
    library.save(&same, &keychain).unwrap();
    assert_eq!(library.record(&id).unwrap()["profile"]["tunnel"]["tunnelID"], json!("t-1"));
    let mut moved = library.edit_of(&id).unwrap();
    moved.tunnel = Some("other.tunnel.example".into());
    library.save(&moved, &keychain).unwrap();
    assert_eq!(
        library.record(&id).unwrap()["profile"]["tunnel"],
        json!({"hostname": "other.tunnel.example"})
    );
    let mut cleared = library.edit_of(&id).unwrap();
    cleared.tunnel = Some(String::new());
    library.save(&cleared, &keychain).unwrap();
    assert!(library.record(&id).unwrap()["profile"].get("tunnel").is_none());
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn a_set_up_tunnel_is_kept_with_its_identifiers_and_approved() {
    let path = scratch("library-set-tunnel");
    let keychain = Memory::default();
    let mut library = Library::open(&path).unwrap();
    let id = library.save(&edit("box", KeyChoice::None, None), &keychain).unwrap();
    let tunnel = json!({"hostname": "box.example.org", "tunnelID": "T", "accountID": "A"});
    library.set_tunnel(&id, Some(tunnel.clone()), &keychain).unwrap();
    let profile = library.record(&id).unwrap()["profile"].clone();
    assert_eq!(profile["tunnel"], tunnel);
    assert_eq!(
        pair(library.snapshot(), "approvals", &id).cloned(),
        Some(json!(security_digest(&profile)))
    );
    assert_eq!(
        library.hosts().iter().find(|h| h.id == id).unwrap().tunnel.as_deref(),
        Some("box.example.org")
    );
    library.set_tunnel(&id, None, &keychain).unwrap();
    assert!(library.record(&id).unwrap()["profile"].get("tunnel").is_none());
    assert!(library.set_tunnel(&id, Some(json!({"hostname": "bad name"})), &keychain).is_err());
    assert!(library.set_tunnel("gone", None, &keychain).is_err());
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// `TunnelRoute` as the Mac app encodes it (`IdentityTests`, the same text):
/// part of the route, and so of the digest; absent when there is none.
#[test]
fn a_tunnel_is_encoded_and_checked_as_swift_does() {
    let tunnel = json!({"tunnelID": "c0ffee", "hostname": "box.example.org"});
    let mut text = String::new();
    canonical(&tunnel, &mut text);
    assert_eq!(text, r#"{"hostname":"box.example.org","tunnelID":"c0ffee"}"#);

    let plain = new_profile("A", "lab", "login.example.org", "ada", 22, true);
    let mut routed = plain.clone();
    routed["tunnel"] = tunnel;
    assert!(validate(&plain).is_ok() && validate(&routed).is_ok());
    assert_ne!(security_digest(&plain), security_digest(&routed));
    for bad in ["", "box example.org", "https://box.example.org"] {
        let mut invalid = plain.clone();
        invalid["tunnel"] = json!({"hostname": bad});
        assert!(validate(&invalid).is_err(), "{bad:?}");
    }
}
