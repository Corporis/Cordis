//! A host's page under Settings ▸ Identities (`HostIdentitySettings`):
//! where it is, how it logs in, what this device keeps for it, the keys a
//! server was asked to let in, and its one-time-code seed.

use tether_desktop::hosts::Host;
use tether_desktop::library::Library;
use tether_desktop::library::authorization::Authorization;
use tether_ui::{Group, Page, Row, Tone};

use crate::settings_window::identity::HostForm;

/// `HostIdentitySettings`.
pub(in crate::settings_window) fn host_page(
    library: Option<&Library>,
    id: &str,
    form: &HostForm,
    tunnel: Option<&str>,
) -> Page {
    let key = format!("host-{id}-{}", form.serial);
    let host = library.and_then(|l| l.hosts().into_iter().find(|h| h.id == id));
    let (Some(library), Some(host)) = (library, host) else {
        return Page { key, title: "Host".into(), back: true, ..Page::default() };
    };
    let mut groups = vec![
        connection_group(&host, &library.hosts(), tunnel, protected(library, id)),
        authentication_group(library, &host),
        device_group(library, &host),
        authorization_group(&library.authorizations(id), form),
        otp_group(),
    ];
    let mut last =
        vec![Row::Button {
            id: "delete".into(), title: "Delete Host…".into(), destructive: true
        }];
    if let Some(problem) = library.problem.clone() {
        last.insert(0, Row::Note { text: problem, tone: Tone::Danger });
    }
    groups.push(Group { header: None, rows: last });
    Page {
        key,
        title: host.label.clone(),
        subtitle: "Identity and authentication".into(),
        back: true,
        groups,
        buttons: Vec::new(),
    }
}

fn value(label: &str, value: impl Into<String>) -> Row {
    Row::Value { label: label.into(), value: value.into() }
}

fn button(id: &str, title: &str) -> Row {
    Row::Button { id: id.into(), title: title.into(), destructive: false }
}

/// Whether the host's tunnel has Cloudflare Access in front of it.
fn protected(library: &Library, id: &str) -> bool {
    library
        .record(id)
        .is_some_and(|record| record["profile"]["tunnel"]["accessAppID"].as_str().is_some())
}

/// Where it is, the way there, and the tunnel's Set Up or Remove — or, while
/// one runs, what it is doing. A tunnel with no Access in front of it says
/// so, and offers it.
fn connection_group(host: &Host, hosts: &[Host], working: Option<&str>, protected: bool) -> Group {
    let mut rows = vec![
        value("Host", host.hostname.clone()),
        value("User", host.username.clone()),
        value("Port", host.port.to_string()),
    ];
    // The way there, only when it is not the address alone.
    if !host.jumps.is_empty() {
        let names: Vec<String> = host
            .jumps
            .iter()
            .map(|id| {
                hosts
                    .iter()
                    .find(|hop| &hop.id == id)
                    .map_or_else(|| "Missing Host".to_owned(), Host::display_name)
            })
            .collect();
        rows.push(value("Jump Host", names.join(" → ")));
    }
    if let Some(tunnel) = &host.tunnel {
        rows.push(value("Tunnel", tunnel.clone()));
    }
    // This machine needs no way to itself.
    match (working, &host.tunnel) {
        _ if host.is_local() => {}
        (Some(text), _) => rows.push(Row::Note { text: text.to_owned(), tone: Tone::Secondary }),
        (None, None) => rows.push(button("tunnel-setup", "Set Up Tunnel…")),
        (None, Some(_)) => {
            if !protected {
                rows.push(Row::Note {
                    text: "Anyone can reach this host's SSH port through its tunnel.".into(),
                    tone: Tone::Warning,
                });
                rows.push(button("tunnel-protect", "Protect with Access"));
            }
            rows.push(Row::Button {
                id: "tunnel-remove".into(),
                title: "Remove Tunnel…".into(),
                destructive: true,
            });
        }
    }
    if let Some(issue) = host.problem.clone() {
        rows.push(Row::Note { text: issue, tone: Tone::Warning });
    }
    rows.push(Row::Link {
        id: "edit".into(),
        title: "Edit Host".into(),
        icon: None,
        mark: None,
        help: None,
    });
    Group { header: Some("Connection".into()), rows }
}

/// How it logs in, the device that answers for its codes, and a conflict
/// two devices left, with the two ways to settle it.
fn authentication_group(library: &Library, host: &Host) -> Group {
    let record = library.record(&host.id).cloned().unwrap_or_default();
    let authentication = &record["profile"]["authentication"];
    let text = |value: &serde_json::Value| value.as_str().unwrap_or_default().to_owned();
    let keyed = host.key_secret.is_some() || host.key_path.is_some() || host.default_keys;
    let mut rows = vec![
        value("Identity", text(&authentication["identity"]["name"])),
        value("Method", if keyed { "Key" } else { "Password" }),
        value("Confirmation", text(&authentication["confirmation"])),
    ];
    if authentication["otp"].is_object() {
        rows.push(value("MFA", "TOTP"));
        rows.push(value("Challenge", text(&authentication["otpPrompt"])));
        rows.push(Row::Picker {
            id: "mfa-device".into(),
            label: "MFA Device".into(),
            value: approval_device_name(library, &host.id),
        });
    }
    let conflicts = library.conflicts(&host.id);
    for conflict in &conflicts {
        let shown = |side: &Option<String>| side.clone().unwrap_or_else(|| "Deleted".into());
        rows.push(value(&format!("{} · This Device", conflict.field), shown(&conflict.local)));
        rows.push(value(&format!("{} · iCloud", conflict.field), shown(&conflict.remote)));
    }
    if !conflicts.is_empty() {
        rows.push(button("resolve-local", "Keep This Device’s Changes"));
        rows.push(button("resolve-remote", "Use iCloud Changes"));
    }
    Group { header: Some("Authentication".into()), rows }
}

/// The picker's value: this device, or the paired device named.
fn approval_device_name(library: &Library, host: &str) -> String {
    let Some(device) = library.approval_device(host) else { return "This Device".into() };
    library
        .trusted_devices()
        .into_iter()
        .find(|(id, _)| *id == device)
        .map_or_else(|| "Unknown Device".into(), |(_, name)| name)
}

/// What this device logs in with, or Create SSH Key when nothing.
fn device_group(library: &Library, host: &Host) -> Group {
    let rows = if let Some(public) = library.public_key(&host.id) {
        vec![value("Public Key", public), button("copy-public-key", "Copy Public Key")]
    } else if let Some(path) = &host.key_path {
        vec![value("SSH Key", path.clone())]
    } else if host.default_keys {
        vec![value("SSH Key", "Default SSH keys")]
    } else if library.has_key_binding(&host.id) {
        vec![value("SSH Key", "Synced")]
    } else {
        vec![button("create-key", "Create SSH Key")]
    };
    Group { header: Some("This Device".into()), rows }
}

fn field(id: &str, label: &str, value: &str, placeholder: &str, secure: bool) -> Row {
    Row::Field {
        id: id.into(),
        label: label.into(),
        value: value.into(),
        placeholder: placeholder.into(),
        secure,
    }
}

/// `AuthorizationSettings`: a key to ask for, and those asked for.
fn authorization_group(authorizations: &[Authorization], form: &HostForm) -> Group {
    let mut rows = vec![
        field("auth-device", "Device Name", &form.device, "", false),
        field("auth-key", "SSH Public Key", &form.public_key, "ssh-ed25519 AAAA…", false),
    ];
    if form.applying {
        rows.push(Row::Note { text: "Applying…".into(), tone: Tone::Secondary });
    } else {
        rows.push(button("auth-prepare", "Prepare Administrator Request"));
        rows.push(button("auth-install", "Install Public Key on This Host"));
    }
    for authorization in authorizations {
        rows.push(value(&authorization.device, authorization.state.clone()));
        rows.push(button(&format!("auth-copy:{}", authorization.id), "Copy Public Key"));
        if let Some(detail) = &authorization.detail {
            rows.push(Row::Note { text: detail.clone(), tone: Tone::Secondary });
        }
        if authorization.removable() && !form.applying {
            rows.push(Row::Button {
                id: format!("auth-revoke:{}", authorization.id),
                title: "Remove This Authorization".into(),
                destructive: true,
            });
        }
    }
    Group { header: Some("Remote Authorization".into()), rows }
}

/// A seed typed here is never shown again: the field starts empty.
fn otp_group() -> Group {
    let seed = field("otp-seed", "TOTP Secret", "", "TOTP secret or otpauth URI", true);
    Group {
        header: Some("MFA on This Device".into()),
        rows: vec![seed, button("otp-save", "Save MFA Credential")],
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tether_desktop::library::{HostEdit, KeyChoice};

    use super::*;

    struct NoKeychain;
    impl tether_desktop::library::Keychain for NoKeychain {
        fn password(&self, _: &str) -> Result<Option<String>, String> {
            Ok(None)
        }
        fn remember(&self, _: &str, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn forget_password(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn forget_credential(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn keep_credential(&self, _: &str, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
    }

    fn library(name: &str) -> (Library, String, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("tether-host-page-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut library = Library::open(&dir.join("identity.sqlite")).unwrap();
        let edit = HostEdit {
            id: None,
            original: None,
            label: "web".into(),
            hostname: "w.example".into(),
            username: "ada".into(),
            port: 22,
            key: KeyChoice::None,
            password: None,
            identity: None,
            confirmation: None,
            otp_prompt: None,
            jumps: None,
            tunnel: None,
        };
        let id = library.save(&edit, &NoKeychain).unwrap();
        (library, id, dir)
    }

    fn ids(page: &Page) -> Vec<String> {
        page.groups
            .iter()
            .flat_map(|group| &group.rows)
            .filter_map(|row| match row {
                Row::Button { id, .. } | Row::Field { id, .. } | Row::Picker { id, .. } => {
                    Some(id.clone())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_host_without_a_key_offers_one_and_a_seed_field_that_starts_empty() {
        let (library, id, dir) = library("keyless");
        let page = host_page(Some(&library), &id, &HostForm::default(), None);
        assert_eq!(
            ids(&page),
            [
                "tunnel-setup",
                "create-key",
                "auth-device",
                "auth-key",
                "auth-prepare",
                "auth-install",
                "otp-seed",
                "otp-save",
                "delete",
            ]
        );
        let seed = page.groups.iter().flat_map(|g| &g.rows).find_map(|row| match row {
            Row::Field { id, value, secure, .. } if id == "otp-seed" => {
                Some((value.clone(), *secure))
            }
            _ => None,
        });
        assert_eq!(seed, Some((String::new(), true)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_key_made_here_shows_its_public_half_and_a_conflict_its_two_sides() {
        let (mut library, id, dir) = library("keyed");
        library.generate_key(&id, &NoKeychain).unwrap();
        library
            .update(&NoKeychain, false, |state| {
                let mut record =
                    tether_desktop::library::pair(state, "records", &id).cloned().unwrap();
                record["conflicts"] = json!({"label": {"local": "Im15Ig==", "remote": null}});
                tether_desktop::library::set_pair(state, "records", &id, Some(record));
                Ok(())
            })
            .unwrap();
        let page =
            host_page(Some(&library), &id, &HostForm { serial: 4, ..HostForm::default() }, None);
        assert_eq!(page.key, format!("host-{id}-4"));
        let shown = ids(&page);
        assert!(shown.starts_with(&[
            "tunnel-setup".into(),
            "resolve-local".into(),
            "resolve-remote".into(),
            "copy-public-key".into()
        ]));
        let values: Vec<String> = page.groups[1]
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Value { label, value } => Some(format!("{label}={value}")),
                _ => None,
            })
            .collect();
        assert!(values.contains(&"label · This Device=\"my\"".to_owned()), "{values:?}");
        assert!(values.contains(&"label · iCloud=Deleted".to_owned()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_tunnel_without_access_says_so_and_offers_it() {
        let (mut library, id, dir) = library("tunnel");
        let tunnel = json!({"hostname": "box.example.org", "accountID": "A", "tunnelID": "T"});
        library.set_tunnel(&id, Some(tunnel.clone()), &NoKeychain).unwrap();
        let open = host_page(Some(&library), &id, &HostForm::default(), None);
        assert!(ids(&open).starts_with(&["tunnel-protect".into(), "tunnel-remove".into()]));
        let mut guarded = tunnel;
        guarded["accessAppID"] = "APP".into();
        library.set_tunnel(&id, Some(guarded), &NoKeychain).unwrap();
        let shut = host_page(Some(&library), &id, &HostForm::default(), None);
        assert_eq!(ids(&shut)[0], "tunnel-remove");
        let _ = std::fs::remove_dir_all(dir);
    }
}
