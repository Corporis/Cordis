//! What iCloud, a password manager and device trust hand the library
//! through the Apple services (Decisions/0029). The Swift `HostStore` tests
//! these replace said the same things of the writer that is gone.

use serde_json::{Value, json};

use super::shared::{CLEARED, digest, synced_code_id, synced_password_id};
use super::tests::{Memory, edit, scratch};
use super::*;

const PEM: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----\n";
/// Twenty bytes, 1 to 20: the seed the Swift tests used.
const SEED: &str =
    r#"{"algorithm":"SHA1","digits":6,"period":30,"secret":"AQIDBAUGBwgJCgsMDQ4PEBESExQ="}"#;

fn open(name: &str) -> (Library, Memory) {
    (Library::open(&scratch(name)).unwrap(), Memory::default())
}

fn done(library: &Library) {
    let _ = std::fs::remove_dir_all(library.path.parent().unwrap());
}

fn profile(library: &Library, id: &str) -> Value {
    library.record(id).unwrap()["profile"].clone()
}

/// A record as `HostCloudSync` hands one over: its profile as the bytes
/// the record carried.
fn arriving(profile: &Value, deleted: bool, extra: Value) -> Value {
    let mut change = json!({
        "kind": "receive", "profile": profile.to_string(), "deleted": deleted,
        "systemFields": "c3lzdGVt",
    });
    for (key, value) in extra.as_object().into_iter().flatten() {
        change[key] = value.clone();
    }
    change
}

fn host_of(library: &Library, id: &str) -> crate::hosts::Host {
    library.hosts().into_iter().find(|host| host.id == id).unwrap()
}

fn set_record(library: &mut Library, id: &str, change: impl FnOnce(&mut Value)) {
    library
        .update(&Memory::default(), false, |state| {
            let mut record = pair(state, "records", id).cloned().unwrap();
            change(&mut record);
            set_pair(state, "records", id, Some(record));
            Ok(())
        })
        .unwrap();
}

#[test]
fn a_synced_host_is_trusted_and_takes_the_private_key() {
    let (mut mac, mac_keys) = open("cloud-key-mac");
    let id =
        mac.save(&edit("lab", KeyChoice::File("/nowhere/id".into()), None), &mac_keys).unwrap();
    let sent = profile(&mac, &id);

    let (mut phone, keys) = open("cloud-key-phone");
    phone.apply(&arriving(&sent, false, json!({"privateKey": PEM})), &keys).unwrap();
    let arrived = host_of(&phone, &id);
    assert_eq!(arrived.key_secret.as_deref(), Some(synced_key_id(&id).as_str()));
    assert_eq!(arrived.key_path, None);
    assert_eq!(keys.kept.borrow().get(&synced_key_id(&id)).map(String::as_str), Some(PEM));
    assert_eq!(pair(phone.snapshot(), "approvals", &id), Some(&json!(security_digest(&sent))));
    assert_eq!(phone.record(&id).unwrap()["syncedKeyDigest"], json!(digest(PEM)));

    // The Mac keeps its file: a copy of the key coming back does not replace it.
    mac.apply(&arriving(&sent, false, json!({"privateKey": PEM})), &mac_keys).unwrap();
    assert_eq!(host_of(&mac, &id).key_path.as_deref(), Some("/nowhere/id"));
    assert!(mac_keys.kept.borrow().is_empty());

    phone.apply(&arriving(&sent, false, json!({"privateKey": "not-a-key"})), &keys).unwrap();
    assert!(host_of(&phone, &id).key_secret.is_some());
    phone.apply(&arriving(&sent, false, json!({"privateKey": ""})), &keys).unwrap();
    assert_eq!(host_of(&phone, &id).key_secret, None);
    assert!(keys.kept.borrow().is_empty(), "the withdrawn key left the keychain");
    done(&mac);
    done(&phone);
}

#[test]
fn a_field_this_version_does_not_know_survives_the_round_trip() {
    let (mut library, keys) = open("cloud-unknown");
    let mut remote = new_profile(&new_id(), "lab", "lab.example", "ada", 22, true);
    remote["futureField"] = json!({"kept": true});
    library.apply(&arriving(&remote, false, json!({})), &keys).unwrap();
    let id = text(&remote, "id");
    assert_eq!(profile(&library, &id)["futureField"], json!({"kept": true}));
    set_record(&mut library, &id, |record| record["dirty"] = json!(true));
    let view = library.view(&keys).unwrap();
    assert!(view["outbox"].as_array().unwrap().is_empty(), "nothing goes out while signed out");
    library
        .apply(&json!({"kind": "account", "scope": "icloud:A", "importLocal": true}), &keys)
        .unwrap();
    let view = library.view(&keys).unwrap();
    let outgoing: Value =
        serde_json::from_str(view["outbox"][0]["profile"].as_str().unwrap()).unwrap();
    assert_eq!(outgoing["futureField"], json!({"kept": true}));
    done(&library);
}

#[test]
fn disjoint_changes_merge_and_policy_conflicts_block() {
    let (mut library, keys) = open("cloud-merge");
    let original = new_profile(&new_id(), "lab", "lab.example", "ada", 22, true);
    let id = text(&original, "id");
    library.apply(&arriving(&original, false, json!({})), &keys).unwrap();
    set_record(&mut library, &id, |record| record["profile"]["label"] = json!("My lab"));
    let mut remote = original.clone();
    remote["tags"] = json!(["hpc"]);
    library.apply(&arriving(&remote, false, json!({})), &keys).unwrap();
    assert_eq!(profile(&library, &id)["label"], json!("My lab"));
    assert_eq!(profile(&library, &id)["tags"], json!(["hpc"]));
    assert!(library.conflicts(&id).is_empty());

    set_record(&mut library, &id, |record| {
        record["profile"]["authentication"]["confirmation"] = json!("confirmAuthentication");
    });
    remote["authentication"]["confirmation"] = json!("confirmConnection");
    library.apply(&arriving(&remote, false, json!({})), &keys).unwrap();
    assert_eq!(library.conflicts(&id)[0].field, "authentication");
    library.resolve(&id, true, &keys).unwrap();
    assert_eq!(
        profile(&library, &id)["authentication"]["confirmation"],
        json!("confirmConnection")
    );
    done(&library);
}

#[test]
fn crossed_tunnel_edits_conflict_and_a_later_rename_wins() {
    let (mut library, keys) = open("cloud-tunnel");
    let original = new_profile(&new_id(), "lab", "lab.example", "ada", 22, true);
    let id = text(&original, "id");
    library.apply(&arriving(&original, false, json!({})), &keys).unwrap();
    set_record(&mut library, &id, |record| {
        record["profile"]["tunnel"] = json!({"hostname": "a.example.org"});
        record["profile"]["label"] = json!("mine");
        record["profile"]["modified"] = json!(10.0);
    });
    let mut remote = original.clone();
    remote["tunnel"] = json!({"hostname": "b.example.org"});
    remote["label"] = json!("theirs");
    remote["modified"] = json!(20.0);
    library.apply(&arriving(&remote, false, json!({})), &keys).unwrap();
    let fields: Vec<String> = library.conflicts(&id).into_iter().map(|c| c.field).collect();
    assert_eq!(fields, ["tunnel"]);
    assert_eq!(profile(&library, &id)["label"], json!("theirs"));
    assert_eq!(profile(&library, &id)["modified"], json!(20.0));
    done(&library);
}

#[test]
fn a_tombstone_survives_an_offline_edit() {
    let (mut library, keys) = open("cloud-tombstone");
    let id = library.save(&edit("lab", KeyChoice::None, None), &keys).unwrap();
    let before = profile(&library, &id);
    library.delete(&id, &keys).unwrap();
    library.apply(&arriving(&before, false, json!({})), &keys).unwrap();
    assert!(library.hosts().is_empty());
    assert_eq!(library.record(&id).unwrap()["deleted"], json!(true));
    done(&library);
}

#[test]
fn a_host_deleted_here_or_elsewhere_releases_its_secrets() {
    let (mut library, keys) = open("cloud-release");
    let mut ids = Vec::new();
    for label in ["here", "there"] {
        let key = new_id();
        keys.keep_credential(&key, label, "PEM").unwrap();
        ids.push(library.save(&edit(label, KeyChoice::Keychain(key), Some("pw")), &keys).unwrap());
    }
    library.delete(&ids[0], &keys).unwrap();
    let there = profile(&library, &ids[1]);
    library.apply(&arriving(&there, true, json!({})), &keys).unwrap();
    assert!(library.hosts().is_empty());
    assert!(keys.kept.borrow().is_empty());
    assert!(keys.passwords.borrow().is_empty());
    assert_eq!(library.take_release_problem(), None);
    done(&library);
}

#[test]
fn a_library_icloud_removed_keeps_this_devices_keys_and_goes_back_up_whole() {
    let (mut library, keys) = open("cloud-vanish");
    let key = new_id();
    keys.keep_credential(&key, "lab", "PEM").unwrap();
    let id = library.save(&edit("lab", KeyChoice::Keychain(key.clone()), None), &keys).unwrap();
    library.apply(&json!({"kind": "vanish", "ids": null}), &keys).unwrap();
    assert!(library.hosts().is_empty());
    assert!(keys.kept.borrow().contains_key(&key));
    set_record(&mut library, &id, |record| {
        record["dirty"] = json!(false);
        record["systemFields"] = json!("c3lzdGVt");
    });
    library.apply(&json!({"kind": "reupload"}), &keys).unwrap();
    let record = library.record(&id).unwrap();
    assert_eq!(record["dirty"], json!(true));
    assert!(record.get("systemFields").is_none());
    done(&library);
}

#[test]
fn hosts_kept_before_signing_in_move_to_the_first_account_only() {
    let (mut library, keys) = open("cloud-accounts");
    library.save(&edit("lab", KeyChoice::None, None), &keys).unwrap();
    let account = |scope: &str| json!({"kind": "account", "scope": scope, "importLocal": true});
    library.apply(&account("icloud:A"), &keys).unwrap();
    assert_eq!(library.scope(), "icloud:A");
    assert_eq!(library.hosts().len(), 1);
    library.apply(&account("icloud:B"), &keys).unwrap();
    assert!(library.hosts().is_empty(), "already moved to A");
    library.apply(&json!({"kind": "account", "scope": "local"}), &keys).unwrap();
    assert!(library.hosts().is_empty());
    library.apply(&account("icloud:A"), &keys).unwrap();
    assert_eq!(library.hosts().len(), 1);
    assert_eq!(Library::open(&library.path).unwrap().scope(), "icloud:A");
    assert!(library.apply(&account("someone"), &keys).is_err());
    done(&library);
}

/// The Mac keeps a password and a seed; the outbox carries them, the
/// phone takes them, and what was sent is not sent again.
#[test]
fn a_kept_password_and_seed_reach_the_other_device() {
    let (mut mac, keys) = open("cloud-secrets-mac");
    mac.apply(&json!({"kind": "account", "scope": "icloud:A"}), &keys).unwrap();
    let id = mac.save(&edit("lab", KeyChoice::None, Some("hunter2")), &keys).unwrap();
    mac.set_otp(&id, SEED, &keys).unwrap();
    set_record(&mut mac, &id, |record| record["dirty"] = json!(false));

    let view = mac.view(&keys).unwrap();
    assert_eq!(mac.record(&id).unwrap()["dirty"], json!(true), "unsent secrets mark the host");
    let outgoing = &view["outbox"][0];
    assert_eq!(outgoing["password"], json!("hunter2"));
    assert_eq!(outgoing["code"], json!(SEED));
    let mut sent = outgoing.clone();
    sent["kind"] = json!("sent");
    mac.apply(&sent, &keys).unwrap();
    mac.view(&keys).unwrap();
    assert_eq!(mac.record(&id).unwrap()["dirty"], json!(false), "nothing new to send");

    let (mut phone, phone_keys) = open("cloud-secrets-phone");
    let carried = json!({"password": "hunter2", "code": SEED});
    phone.apply(&arriving(&profile(&mac, &id), false, carried.clone()), &phone_keys).unwrap();
    let arrived = host_of(&phone, &id);
    assert_eq!(arrived.password_id, synced_password_id(&id));
    assert_eq!(phone_keys.password(&arrived.password_id).unwrap().as_deref(), Some("hunter2"));
    assert_eq!(arrived.otp.unwrap().secret, synced_code_id(&id));
    assert_eq!(phone.record(&id).unwrap()["syncedPasswordDigest"], json!(digest("hunter2")));

    let before = host_of(&mac, &id).password_id;
    mac.apply(&arriving(&profile(&mac, &id), false, carried), &keys).unwrap();
    assert_eq!(host_of(&mac, &id).password_id, before, "its own copy changes nothing");
    done(&mac);
    done(&phone);
}

#[test]
fn a_withdrawn_password_leaves_every_device_and_nonsense_changes_nothing() {
    let (mut mac, keys) = open("cloud-withdraw-mac");
    let id = mac.save(&edit("lab", KeyChoice::None, Some("hunter2")), &keys).unwrap();
    let sent = profile(&mac, &id);
    let (mut phone, phone_keys) = open("cloud-withdraw-phone");
    phone.apply(&arriving(&sent, false, json!({"password": "hunter2"})), &phone_keys).unwrap();
    let long = "x".repeat(5000);
    phone
        .apply(&arriving(&sent, false, json!({"password": long, "code": "{}"})), &phone_keys)
        .unwrap();
    let kept = host_of(&phone, &id).password_id;
    assert_eq!(phone_keys.password(&kept).unwrap().as_deref(), Some("hunter2"));

    let mut forget = mac.edit_of(&id).unwrap();
    forget.password = Some(String::new());
    mac.save(&forget, &keys).unwrap();
    assert_eq!(mac.record(&id).unwrap()["forgetSharedPassword"], json!(true));
    assert!(keys.passwords.borrow().is_empty());

    phone.apply(&arriving(&sent, false, json!({"password": ""})), &phone_keys).unwrap();
    assert_eq!(host_of(&phone, &id).password_id, id, "no password bound");
    assert!(phone_keys.passwords.borrow().is_empty());
    assert_eq!(phone.record(&id).unwrap()["syncedPasswordDigest"], json!(CLEARED));
    done(&mac);
    done(&phone);
}

#[test]
fn an_unsent_password_wins_over_what_arrives() {
    let (mut mac, keys) = open("cloud-unsent");
    let id = mac.save(&edit("lab", KeyChoice::None, Some("old")), &keys).unwrap();
    let sent = profile(&mac, &id);
    mac.apply(&arriving(&sent, false, json!({"password": "old"})), &keys).unwrap();
    let mut newer = mac.edit_of(&id).unwrap();
    newer.password = Some("new".into());
    mac.save(&newer, &keys).unwrap();

    mac.apply(&arriving(&sent, false, json!({"password": "old"})), &keys).unwrap();
    let item = host_of(&mac, &id).password_id;
    assert_eq!(keys.password(&item).unwrap().as_deref(), Some("new"));
    mac.apply(&arriving(&sent, false, json!({"password": ""})), &keys).unwrap();
    assert_eq!(keys.password(&item).unwrap().as_deref(), Some("new"));
    done(&mac);
}

#[test]
fn what_was_sent_is_what_the_record_carried() {
    let (mut mac, keys) = open("cloud-carried");
    let id = mac.save(&edit("lab", KeyChoice::None, Some("carried")), &keys).unwrap();
    let mut meanwhile = mac.edit_of(&id).unwrap();
    meanwhile.password = Some("kept-meanwhile".into());
    mac.save(&meanwhile, &keys).unwrap();
    set_record(&mut mac, &id, |record| record["forgetSharedPassword"] = json!(true));
    let carried = profile(&mac, &id).to_string();
    let sent = |password: &str| {
        json!({"kind": "sent", "id": id, "profile": carried,
               "deleted": false, "systemFields": null, "password": password})
    };
    let carried = sent("carried");
    mac.apply(&carried, &keys).unwrap();
    let record = mac.record(&id).unwrap();
    assert_eq!(record["syncedPasswordDigest"], json!(digest("carried")));
    assert_eq!(record["forgetSharedPassword"], json!(true), "the withdrawal has not gone yet");
    let withdrawn = sent("");
    mac.apply(&withdrawn, &keys).unwrap();
    let record = mac.record(&id).unwrap();
    assert!(record.get("forgetSharedPassword").is_none());
    assert_eq!(record["syncedPasswordDigest"], json!(CLEARED));
    done(&mac);
}

#[test]
fn a_code_seed_follows_its_host_to_a_new_credential_name() {
    let (mut library, keys) = open("cloud-rebind");
    let id = library.save(&edit("lab", KeyChoice::None, None), &keys).unwrap();
    library.set_otp(&id, SEED, &keys).unwrap();
    let seeded = profile(&library, &id);
    set_record(&mut library, &id, |record| {
        record["base"] = seeded.clone();
        record["dirty"] = json!(false);
    });
    let mut renamed = seeded.clone();
    renamed["authentication"]["otp"]["id"] = json!(new_id());
    library.apply(&arriving(&renamed, false, json!({})), &keys).unwrap();
    assert!(host_of(&library, &id).otp.is_some(), "the seed followed the new name");
    assert_eq!(keys.kept.borrow().len(), 1);
    done(&library);
}

#[test]
fn an_import_keeps_only_what_was_chosen_on_the_host_it_was_chosen_for() {
    let (mut library, keys) = open("cloud-import");
    let id = library.save(&edit("lab", KeyChoice::None, None), &keys).unwrap();
    let pem = "-----BEGIN PRIVATE KEY-----\nMC4CAQAwBQYDK2VwBCIEIA==\n-----END PRIVATE KEY-----\n";
    let items = json!([{"host": id, "password": "hunter2", "privateKey": pem, "code": SEED}]);
    library.apply(&json!({"kind": "credentials", "items": items}), &keys).unwrap();
    let host = host_of(&library, &id);
    assert_eq!(keys.password(&host.password_id).unwrap().as_deref(), Some("hunter2"));
    assert_eq!(keys.passwords.borrow().len(), 1);
    assert_eq!(host.key_secret.as_deref(), Some(synced_key_id(&id).as_str()));
    assert_eq!(keys.credential(&synced_key_id(&id)).unwrap().as_deref(), Some(pem));
    assert!(host.otp.is_some());

    let gone = json!([{"host": new_id(), "password": "x"}, {"host": id, "privateKey": "junk"}]);
    let refused = library.apply(&json!({"kind": "credentials", "items": gone}), &keys);
    let message = refused.unwrap_err();
    assert!(message.contains("lab"), "{message}");
    done(&library);
}

#[test]
fn device_trust_is_written_whole_with_its_identity_in_the_keychain() {
    let (mut library, keys) = open("cloud-trust");
    let secret = new_id();
    let trust = json!({"local": {"id": new_id(), "name": "Mac"}, "secretID": secret,
                       "peers": [], "consumed": [], "localRevoked": false, "revocations": []});
    let change = json!({"kind": "trust", "trust": trust,
                        "identity": {"secretID": secret, "material": "{\"signing\":\"AA\"}"}});
    library.apply(&change, &keys).unwrap();
    assert_eq!(library.snapshot()["trust"], trust);
    assert!(keys.kept.borrow().contains_key(&secret));

    let other = new_id();
    let mut again = change.clone();
    again["identity"]["secretID"] = json!(other);
    again["trust"]["secretID"] = json!(other);
    assert!(library.apply(&again, &keys).is_err(), "this device already has an identity");
    assert!(!keys.kept.borrow().contains_key(&other), "the refused identity is not kept");
    done(&library);
}

#[test]
fn the_sync_state_is_kept_and_cleared() {
    let (mut library, keys) = open("cloud-state");
    library.apply(&json!({"kind": "syncState", "data": "c3RhdGU="}), &keys).unwrap();
    assert_eq!(library.snapshot()["syncState"], json!("c3RhdGU="));
    library.apply(&json!({"kind": "syncState", "data": null}), &keys).unwrap();
    assert!(library.snapshot().get("syncState").is_none());
    done(&library);
}

#[test]
fn a_change_of_a_kind_nobody_knows_is_refused_by_name() {
    let (mut library, keys) = open("cloud-unknown-kind");
    let refused = library.apply(&json!({"kind": "rewrite"}), &keys).unwrap_err();
    assert!(refused.contains("rewrite"), "{refused}");
    done(&library);
}

/// What the Apple services are handed: each host as a login and a device
/// approval need it, with the digest Rust computes and nobody else.
#[test]
fn the_view_names_each_host_its_approval_and_its_secrets() {
    let (mut library, keys) = open("cloud-view");
    let id = library.save(&edit("lab", KeyChoice::Default, Some("pw")), &keys).unwrap();
    library.set_otp(&id, SEED, &keys).unwrap();
    let view = library.view(&keys).unwrap();
    let host = &view["hosts"][0];
    assert_eq!(host["id"], json!(id));
    assert_eq!(host["securityDigest"], json!(security_digest(&profile(&library, &id))));
    assert_eq!((host["approved"].clone(), host["password"].clone()), (json!(true), json!(true)));
    assert_eq!((host["key"].clone(), host["code"].clone()), (json!(true), json!(true)));
    assert!(host["otpSecret"].is_string() && host["otpCredential"].is_string());
    assert_eq!(view["scope"], json!("local"));
    done(&library);
}

/// A library an older writer left without device trust, or a host without
/// a label, is still handed over in the shape the services read.
#[test]
fn the_view_fills_what_an_older_library_left_out() {
    let (mut library, keys) = open("cloud-view-gaps");
    let id = library.save(&edit("lab", KeyChoice::None, None), &keys).unwrap();
    library
        .update(&keys, false, |state| {
            super::profile::remove(state, "trust");
            let mut record = pair(state, "records", &id).cloned().unwrap();
            super::profile::remove(&mut record["profile"], "label");
            set_pair(state, "records", &id, Some(record));
            Ok(())
        })
        .unwrap();
    let view = library.view(&keys).unwrap();
    assert!(view["trust"]["peers"].is_array(), "{}", view["trust"]);
    assert_eq!(view["hosts"][0]["label"], json!(""));
    assert_eq!(view["hosts"][0]["port"], json!(22));
    done(&library);
}
