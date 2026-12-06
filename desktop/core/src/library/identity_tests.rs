use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;

use super::tests::{Memory, edit, scratch};
use super::*;

fn library(name: &str) -> (Library, Memory, String) {
    let path = scratch(name);
    let keychain = Memory::default();
    let mut library = Library::open(&path).unwrap();
    let id = library.save(&edit("web", KeyChoice::None, None), &keychain).unwrap();
    (library, keychain, id)
}

fn done(library: &Library) {
    let _ = std::fs::remove_dir_all(library_dir(library));
}

fn library_dir(library: &Library) -> std::path::PathBuf {
    library.path.parent().unwrap().to_path_buf()
}

fn record_mut(library: &mut Library, id: &str, change: impl FnOnce(&mut Value)) {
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
fn a_key_made_here_is_kept_bound_and_marked_to_sync() {
    let (mut library, keychain, id) = library("identity-key");
    record_mut(&mut library, &id, |record| {
        record["dirty"] = json!(false);
        record["syncedKeyDigest"] = json!("cleared");
        record["forgetSharedKey"] = json!(true);
    });
    assert!(!library.has_key_binding(&id));
    assert_eq!(library.keyless_hosts().len(), 1);
    let public = library.generate_key(&id, &keychain).unwrap();
    let secret = synced_key_id(&id);
    assert!(public.starts_with("ecdsa-sha2-nistp256 "));
    assert!(public.ends_with(&format!(" cordis-{secret}")));
    let pem = keychain.kept.borrow().get(&secret).cloned().unwrap();
    assert!(pem.starts_with("-----BEGIN PRIVATE KEY-----"));
    let record = library.record(&id).unwrap().clone();
    assert_eq!(record["dirty"], json!(true));
    assert!(record.get("syncedKeyDigest").is_none() && record.get("forgetSharedKey").is_none());
    assert_eq!(library.public_key(&id).as_deref(), Some(public.as_str()));
    let host = library.hosts().into_iter().next().unwrap();
    assert_eq!(host.key_secret.as_deref(), Some(secret.as_str()));
    assert!(library.keyless_hosts().is_empty());
    // Deleting the host lets go of the key it made.
    library.delete(&id, &keychain).unwrap();
    assert!(keychain.kept.borrow().is_empty());
    done(&library);
}

#[test]
fn a_key_for_a_deleted_host_is_not_left_in_the_keychain() {
    let (mut library, keychain, id) = library("identity-key-deleted");
    library.delete(&id, &keychain).unwrap();
    assert_eq!(library.generate_key(&id, &keychain), Err(NEEDS_REVIEW.into()));
    assert!(keychain.kept.borrow().is_empty());
    done(&library);
}

#[test]
fn a_one_time_code_seed_is_kept_and_the_host_asks_for_codes() {
    let (mut library, keychain, id) = library("identity-otp");
    let seed = crate::totp::Totp::importing("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ").unwrap();
    library.set_otp(&id, &seed.stored_text(), &keychain).unwrap();
    let host = library.hosts().into_iter().next().unwrap();
    let otp = host.otp.clone().unwrap();
    assert_eq!(keychain.kept.borrow().get(&otp.secret), Some(&seed.stored_text()));
    assert!(host.requires_otp);
    // The code was answered by whoever started a live master; it is reused.
    assert!(host.allows_master());
    let profile = &library.record(&id).unwrap()["profile"];
    assert_eq!(
        profile["authentication"]["otp"]["id"],
        json!(name_based_uuid(&format!("totp:{id}")))
    );
    assert_eq!(pair(library.snapshot(), "approvals", &id), Some(&json!(security_digest(profile))));
    // A second seed replaces the first, which leaves the keychain.
    let first = otp.secret;
    library.set_otp(&id, &seed.stored_text(), &keychain).unwrap();
    assert!(!keychain.kept.borrow().contains_key(&first));
    assert_eq!(keychain.kept.borrow().len(), 1);
    done(&library);
}

#[test]
fn a_host_in_conflict_takes_no_seed_until_it_is_settled() {
    let (mut library, keychain, id) = library("identity-otp-conflict");
    let local = STANDARD.encode(br#"{"name":"mine"}"#);
    record_mut(&mut library, &id, |record| {
        record["conflicts"] =
            json!({"tags": {"local": STANDARD.encode(b"[\"a\"]"), "remote": local}});
    });
    assert_eq!(library.set_otp(&id, "{}", &keychain), Err(NEEDS_REVIEW.into()));
    assert!(keychain.kept.borrow().is_empty());
    done(&library);
}

#[test]
fn a_conflict_is_settled_from_either_side_and_trusted_again() {
    for (use_remote, wanted) in [(false, json!(["here"])), (true, json!(["there"]))] {
        let (mut library, keychain, id) = library(&format!("identity-resolve-{use_remote}"));
        record_mut(&mut library, &id, |record| {
            record["dirty"] = json!(false);
            record["conflicts"] = json!({"tags": {
                "local": STANDARD.encode(br#"["here"]"#),
                "remote": STANDARD.encode(br#"["there"]"#),
            }});
        });
        let shown = library.conflicts(&id);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].local.as_deref(), Some(r#"["here"]"#));
        assert_eq!(
            library.hosts()[0].route_problem().as_deref(),
            Some("Resolve configuration conflict")
        );
        library.resolve(&id, use_remote, &keychain).unwrap();
        let record = library.record(&id).unwrap();
        assert_eq!(record["profile"]["tags"], wanted);
        assert_eq!(record["conflicts"], json!({}));
        assert_eq!(record["dirty"], json!(true));
        let digest = security_digest(&record["profile"]);
        assert_eq!(pair(library.snapshot(), "approvals", &id), Some(&json!(digest)));
        assert!(library.hosts()[0].route_problem().is_none());
        done(&library);
    }
}

#[test]
fn settling_moves_a_binding_to_the_credential_the_other_side_named() {
    let (mut library, keychain, id) = library("identity-rebind");
    library.generate_key(&id, &keychain).unwrap();
    let mut authentication = library.record(&id).unwrap()["profile"]["authentication"].clone();
    let old = authentication["primary"]["id"].as_str().unwrap().to_owned();
    authentication["primary"]["id"] = json!("NEW-CREDENTIAL");
    record_mut(&mut library, &id, |record| {
        record["conflicts"] = json!({"authentication": {
            "local": STANDARD.encode(record["profile"]["authentication"].to_string()),
            "remote": STANDARD.encode(authentication.to_string()),
        }});
    });
    library.resolve(&id, true, &keychain).unwrap();
    assert!(pair(library.snapshot(), "bindings", &old).is_none());
    let moved = pair(library.snapshot(), "bindings", "NEW-CREDENTIAL").unwrap();
    assert_eq!(moved["credentialID"], json!("NEW-CREDENTIAL"));
    assert_eq!(keychain.kept.borrow().len(), 1, "the key stayed");
    done(&library);
}

#[test]
fn the_approval_device_is_one_of_the_trusted_peers_or_this_one() {
    let (mut library, keychain, id) = library("identity-approval");
    library
        .update(&keychain, false, |state| {
            state["trust"]["peers"] = json!([
                "P1", {"card": {"id": "P1", "name": "Phone"}, "revoked": false},
                "P2", {"card": {"id": "P2", "name": "Old"}, "revoked": true},
            ]);
            Ok(())
        })
        .unwrap();
    assert_eq!(library.trusted_devices(), [("P1".to_owned(), "Phone".to_owned())]);
    assert_eq!(library.approval_device(&id), None);
    library.set_approval_device(&id, Some("P1"), &keychain).unwrap();
    assert_eq!(library.approval_device(&id).as_deref(), Some("P1"));
    assert!(library.hosts()[0].cross_device_otp);
    let record = library.record(&id).unwrap();
    assert_eq!(
        pair(library.snapshot(), "approvals", &id),
        Some(&json!(security_digest(&record["profile"])))
    );
    library.set_approval_device(&id, None, &keychain).unwrap();
    assert_eq!(library.approval_device(&id), None);
    done(&library);
}

/// A key made for a change the library could not take is let go of; when
/// the keychain will not, that is said with the failure, not dropped.
#[test]
fn a_key_the_keychain_keeps_after_a_failed_change_is_said() {
    let (mut library, keychain, id) = library("identity-rollback");
    let mut stale = Library::open(&library.path).unwrap();
    record_mut(&mut library, &id, |record| record["profile"]["label"] = json!("newer"));
    keychain.refusing.set(true);
    let error = stale.generate_key(&id, &keychain).unwrap_err();
    assert!(error.contains("still in the keychain"), "{error}");
    let seed =
        r#"{"algorithm":"SHA1","digits":6,"period":30,"secret":"AQIDBAUGBwgJCgsMDQ4PEBESExQ="}"#;
    let error = stale.set_otp(&id, seed, &keychain).unwrap_err();
    assert!(error.contains("still in the keychain"), "{error}");
    done(&library);
}
