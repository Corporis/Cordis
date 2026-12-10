//! A host under Settings ▸ Identities: one page that is the host, edited
//! in place and saved as it changes — where it is, how it signs in, the way
//! there, its two-factor secret — and New Host, the same form with Add.
//! A host's keys for other devices are a page pushed over its own.

use std::time::SystemTime;

use cordis_desktop_core::hosts::{ConnectionMethod, Host};
use cordis_desktop_core::library::authorization::Authorization;
use cordis_desktop_core::library::{HostEdit, KeyChoice, Library};
use cordis_desktop_core::ssh_config::abbreviate;
use cordis_ui::{Footer, Group, Icon, Page, Row, RowAction, Tone};

use crate::settings_window::Draft;
use crate::settings_window::draft::{CONFIRMATIONS, confirmation_choice};
use crate::settings_window::identity::HostForm;

/// A saved host's page. `tunnel` is what its tunnel is doing while one is
/// set up or removed.
pub(in crate::settings_window) fn host_page(
    library: Option<&Library>,
    draft: Option<&Draft>,
    id: &str,
    form: &HostForm,
    tunnel: Option<&str>,
) -> Page {
    let host = library.and_then(|l| l.hosts().into_iter().find(|h| h.id == id));
    let (Some(library), Some(host), Some(draft)) = (library, host, draft) else {
        let key = format!("host-{id}");
        return Page { key, title: "Host".into(), back: true, ..Page::default() };
    };
    let key = format!("host-{id}-{}-{}-{}", draft.serial, draft.revision, form.serial);
    let mut groups: Vec<Group> = conflict_group(library, &host).into_iter().collect();
    let hosts = library.hosts();
    let mut connection = connection_rows(draft, &hosts, !host.is_local());
    if let Some(issue) = host.route_problem() {
        connection.push(Row::Note { text: issue, tone: Tone::Warning });
    }
    groups.push(Group { header: Some("Connection".into()), rows: connection });
    groups.push(Group { header: Some("Sign In".into()), rows: sign_in_rows(draft, library) });
    let tunnel = if host.is_local() {
        Vec::new()
    } else {
        tunnel_rows(&host, tunnel, protected(library, id))
    };
    if !tunnel.is_empty() {
        groups.push(Group { header: Some("Tunnel".into()), rows: tunnel });
    }
    groups.push(Group { header: Some("Two-Factor".into()), rows: two_factor_rows(library, &host) });
    groups.push(Group {
        header: None,
        rows: vec![Row::Link {
            id: "authorize".into(),
            title: "Authorize Another Device".into(),
            icon: None,
            mark: None,
            help: None,
        }],
    });
    let delete =
        Row::Button { id: "delete".into(), title: "Delete Host…".into(), destructive: true };
    groups.push(Group { header: None, rows: vec![delete] });
    Page {
        key,
        title: host.label.clone(),
        subtitle: host.address(),
        back: true,
        groups,
        buttons: Vec::new(),
    }
}

/// New Host: the same form, and Add once it can be saved.
pub(in crate::settings_window) fn new_host_page(draft: Option<&Draft>, hosts: &[Host]) -> Page {
    let Some(draft) = draft else {
        return Page::default();
    };
    let mut sign_in = vec![choice(draft)];
    sign_in.extend(secret_rows(draft));
    Page {
        key: format!("new-{}", draft.serial),
        title: "New Host".into(),
        subtitle: String::new(),
        back: true,
        groups: vec![
            Group { header: Some("Connection".into()), rows: connection_rows(draft, hosts, true) },
            Group { header: Some("Sign In".into()), rows: sign_in },
        ],
        buttons: vec![
            Footer { id: "cancel".into(), title: "Cancel".into(), default: false, enabled: true },
            Footer {
                id: "save".into(),
                title: "Add".into(),
                default: true,
                enabled: draft.can_save(),
            },
        ],
    }
}

/// A host's keys for other devices: one to ask for or put on, and those
/// asked for.
pub(in crate::settings_window) fn authorize_page(
    library: Option<&Library>,
    id: &str,
    form: &HostForm,
) -> Page {
    let host = library.and_then(|l| l.hosts().into_iter().find(|h| h.id == id));
    let authorizations = library.map(|l| l.authorizations(id)).unwrap_or_default();
    let mut request = vec![
        field("auth-device", "Device Name", &form.device, "Office iMac", false),
        field("auth-key", "Public Key", &form.public_key, "ssh-ed25519 AAAA…", false),
    ];
    if form.applying {
        request.push(Row::Note { text: "Applying…".into(), tone: Tone::Secondary });
    } else {
        request.push(button("auth-prepare", "Request from Administrator"));
        request.push(button("auth-install", "Install on Host"));
        // This device's own key, in its Secure Enclave (Decisions/0035).
        if cfg!(any(target_os = "macos", target_os = "ios")) {
            request.push(button("auth-this-device", "Install This Device’s Key"));
        }
    }
    request.push(Row::Note {
        text: "Install needs a terminal signed in to this host. A request is kept until an \
               administrator installs it."
            .into(),
        tone: Tone::Secondary,
    });
    let mut groups = vec![Group { header: Some("New Device".into()), rows: request }];
    if !authorizations.is_empty() {
        let rows = authorizations.iter().map(|a| authorization_row(a, form.applying)).collect();
        groups.push(Group { header: Some("Authorized Devices".into()), rows });
    }
    Page {
        key: format!("authorize-{id}-{}", form.serial),
        title: "Authorize Another Device".into(),
        subtitle: host.map(|host| host.label).unwrap_or_default(),
        back: true,
        groups,
        buttons: Vec::new(),
    }
}

fn authorization_row(authorization: &Authorization, applying: bool) -> Row {
    let state = match authorization.state.as_str() {
        "awaitingAdministrator" => "Waiting for an Administrator",
        "installed" => "Installed",
        "revocationPending" => "Removal Pending",
        "revoked" => "Removed",
        "failed" => "Failed",
        other => other,
    };
    let detail = match &authorization.detail {
        Some(detail) => format!("{state} · {detail}"),
        None => state.to_owned(),
    };
    let mut actions = vec![RowAction {
        id: format!("auth-copy:{}", authorization.id),
        icon: Icon::Copy,
        help: "Copy Public Key".into(),
        enabled: true,
    }];
    if authorization.removable() && !applying {
        actions.push(RowAction {
            id: format!("auth-revoke:{}", authorization.id),
            icon: Icon::Trash,
            help: "Remove from Host".into(),
            enabled: true,
        });
    }
    Row::Detail { title: authorization.device.clone(), detail, actions }
}

/// What an empty field that must be filled, or need not be, says.
const REQUIRED: &str = "Required";
const OPTIONAL: &str = "Optional";

fn field(id: &str, label: &str, value: &str, placeholder: &str, secure: bool) -> Row {
    Row::Field {
        id: id.into(),
        label: label.into(),
        value: value.into(),
        placeholder: placeholder.into(),
        secure,
    }
}

fn button(id: &str, title: &str) -> Row {
    Row::Button { id: id.into(), title: title.into(), destructive: false }
}

/// How the host is reached, then where it is: the way there first, since
/// it decides what else is asked — an address and port, the hosts in front
/// of it, or a tunnel's hostname — then its name and user, and what keeps
/// them from being saved. `remote` is every host but this machine's own.
fn connection_rows(draft: &Draft, hosts: &[Host], remote: bool) -> Vec<Row> {
    let edit = &draft.edit;
    let mut rows = Vec::new();
    if remote {
        rows.push(method_choice(edit.method));
    }
    let tunnel = edit.method == Some(ConnectionMethod::Tunnel);
    let name = Some(edit.default_name()).filter(|name| !name.is_empty()).unwrap_or(OPTIONAL);
    rows.push(field("label", "Name", &edit.label, name, false));
    if tunnel {
        let hostname = edit.tunnel.as_deref().unwrap_or_default();
        rows.push(field("tunnel", "Tunnel Hostname", hostname, "ssh.example.org", false));
    } else {
        rows.push(field("address", "Address", &edit.hostname, "server.example.org", false));
    }
    rows.push(field("username", "User", &edit.username, REQUIRED, false));
    if !tunnel {
        rows.push(field("port", "Port", &draft.port, "22", false));
    }
    if edit.method == Some(ConnectionMethod::JumpHosts) {
        rows.push(Row::Picker {
            id: "jump".into(),
            label: "Jump Host".into(),
            value: jumps(edit, hosts),
        });
    }
    let started = !draft.new || !edit.default_name().is_empty() || !edit.username.is_empty();
    if let Some(missing) = draft.missing().filter(|_| started) {
        rows.push(Row::Note { text: missing.into(), tone: Tone::Warning });
    }
    rows
}

/// The way to the host, one of three. A host whose way is not chosen yet
/// shows none raised.
fn method_choice(method: Option<ConnectionMethod>) -> Row {
    let options = vec![
        (Icon::Network, "Direct".into()),
        (Icon::ArrowRight, "Jump Host".into()),
        (Icon::Safari, "Tunnel".into()),
    ];
    let selected = method
        .and_then(|method| ConnectionMethod::ALL.iter().position(|each| *each == method))
        .unwrap_or(usize::MAX);
    Row::Choice { id: "connection-method".into(), label: "Connection".into(), options, selected }
}

fn choice(draft: &Draft) -> Row {
    Row::Choice {
        id: "auth".into(),
        label: "Method".into(),
        options: vec![(Icon::Lock, "Password".into()), (Icon::KeyOutline, "SSH Key".into())],
        selected: usize::from(draft.key),
    }
}

/// The secret: a password, or a key — chosen, made, or the ones `ssh`
/// tries itself.
fn secret_rows(draft: &Draft) -> Vec<Row> {
    let edit = &draft.edit;
    let mut rows = Vec::new();
    if draft.key {
        let shown = match (&draft.picked, &edit.key) {
            (Some(_), _) => "Chosen".to_owned(),
            (_, KeyChoice::Keychain(_)) => "Saved in Cordis".to_owned(),
            (_, KeyChoice::File(path)) => abbreviate(path),
            (_, KeyChoice::Default) => "Default SSH Keys".to_owned(),
            _ => "None".to_owned(),
        };
        rows.push(Row::Press { id: "key".into(), label: "Key".into(), value: shown });
        if let KeyChoice::File(path) = &edit.key {
            rows.extend(certificate_row(path));
        }
    } else {
        // A new host's password may wait to be typed at its first login.
        let prompt = if draft.new { OPTIONAL } else { "" };
        rows.push(field("password", "Password", &draft.password, prompt, true));
    }
    rows
}

/// The key file's certificate, when one is beside it: until when it is
/// good, or that it has run out (Decisions/0036).
fn certificate_row(key: &str) -> Option<Row> {
    let path = match key.strip_prefix("~/") {
        Some(rest) => cordis_desktop_core::home::folder()?.join(rest),
        None => std::path::PathBuf::from(key),
    };
    let text = std::fs::read_to_string(crate::connect::certificate_path(&path)).ok()?;
    let info = cordis_core::ssh::read_certificate(&text).ok()?;
    Some(Row::Value {
        label: "Certificate".into(),
        value: certificate_value(&info, SystemTime::now()),
    })
}

fn certificate_value(info: &cordis_core::ssh::CertificateInfo, now: SystemTime) -> String {
    use cordis_desktop_core::config_import::when;
    match info.valid_before {
        None => "No Expiry".into(),
        Some(until) if info.expired_at(now) => format!("Expired {}", when(until)),
        Some(until) => format!("Until {}", when(until)),
    }
}

/// How it signs in: the method and the secret, the key's public half,
/// and the account and confirmation the library keeps for it.
fn sign_in_rows(draft: &Draft, library: &Library) -> Vec<Row> {
    let edit = &draft.edit;
    let id = edit.id.clone().unwrap_or_default();
    let mut rows = vec![choice(draft)];
    rows.extend(secret_rows(draft));
    if draft.key
        && let Some(public) = library.public_key(&id)
    {
        rows.push(Row::Command {
            label: "Public Key".into(),
            value: public,
            id: "copy-public-key".into(),
            title: "Copy".into(),
            destructive: false,
        });
    }
    rows.push(field(
        "identity",
        "Account Identity",
        edit.identity.as_deref().unwrap_or(""),
        "",
        false,
    ));
    rows.push(Row::Picker {
        id: "confirmation".into(),
        label: "Confirmation".into(),
        value: CONFIRMATIONS[confirmation_choice(edit.confirmation.as_deref())].1.into(),
    });
    if draft.key {
        let made = library.public_key(&id).is_some() || library.has_key_binding(&id);
        let chosen = draft.picked.is_some()
            || matches!(edit.key, KeyChoice::Keychain(_) | KeyChoice::File(_));
        if !made && !chosen {
            rows.push(button("create-key", "Create Key"));
        }
        if chosen {
            rows.push(Row::Button {
                id: "clear-key".into(),
                title: "Remove Key".into(),
                destructive: true,
            });
        }
    }
    rows.extend(
        draft.key_missing().map(|text| Row::Note { text: text.into(), tone: Tone::Warning }),
    );
    if let Some(problem) = &draft.problem {
        rows.push(Row::Note { text: problem.clone(), tone: Tone::Danger });
    }
    rows
}

/// The jump hosts, first to last, by name.
fn jumps(edit: &HostEdit, hosts: &[Host]) -> String {
    let jumps = edit.jumps.as_deref().unwrap_or_default();
    if jumps.is_empty() {
        return "None".to_owned();
    }
    jumps
        .iter()
        .map(|id| {
            hosts
                .iter()
                .find(|host| &host.id == id)
                .map_or_else(|| "Missing Host".to_owned(), Host::display_name)
        })
        .collect::<Vec<_>>()
        .join(" → ")
}

/// The hosts that can stand in front of `edit`: every remote host but it.
pub(crate) fn jump_choices<'a>(edit: &HostEdit, hosts: &'a [Host]) -> Vec<&'a Host> {
    hosts
        .iter()
        .filter(|host| {
            !host.is_local() && !host.hostname.is_empty() && Some(&host.id) != edit.id.as_ref()
        })
        .collect()
}

/// Whether the host's tunnel has Cloudflare Access in front of it.
fn protected(library: &Library, id: &str) -> bool {
    library
        .record(id)
        .is_some_and(|record| record["profile"]["tunnel"]["accessAppID"].as_str().is_some())
}

/// The tunnel's Set Up or Remove — or, while one runs, what it is doing.
/// A tunnel with no Access in front of it says so, and offers it.
fn tunnel_rows(host: &Host, working: Option<&str>, protected: bool) -> Vec<Row> {
    if working.is_none()
        && host.method == Some(ConnectionMethod::Tunnel)
        && host.tunnel_account.is_none()
    {
        return Vec::new();
    }
    match (working, &host.tunnel) {
        (Some(text), _) => vec![Row::Note { text: text.to_owned(), tone: Tone::Secondary }],
        (None, None) => vec![button("tunnel-setup", "Set Up Tunnel…")],
        (None, Some(_)) => {
            let mut rows = Vec::new();
            if !protected {
                rows.push(Row::Note {
                    text: "Anyone can reach this host’s SSH port through its tunnel.".into(),
                    tone: Tone::Warning,
                });
                rows.push(button("tunnel-protect", "Protect with Access"));
            }
            rows.push(Row::Button {
                id: "tunnel-remove".into(),
                title: "Remove Tunnel…".into(),
                destructive: true,
            });
            rows
        }
    }
}

/// Its one-time codes: the prompt they answer and the device that answers,
/// and a secret to keep — never shown again once kept.
fn two_factor_rows(library: &Library, host: &Host) -> Vec<Row> {
    let record = library.record(&host.id).cloned().unwrap_or_default();
    let authentication = &record["profile"]["authentication"];
    let mut rows = Vec::new();
    let has = authentication["otp"].is_object();
    if has {
        rows.push(field(
            "otp",
            "Code Prompt",
            authentication["otpPrompt"].as_str().unwrap_or_default(),
            "Verification code:",
            false,
        ));
        rows.push(Row::Picker {
            id: "mfa-device".into(),
            label: "Codes From".into(),
            value: approval_device_name(library, &host.id),
        });
    }
    rows.push(field("otp-seed", "Secret Key", "", "Base32 secret or otpauth:// link", true));
    rows.push(button("otp-save", if has { "Replace Secret" } else { "Save Secret" }));
    rows.push(Row::Note {
        text: "Cordis fills in the code when the server asks for it.".into(),
        tone: Tone::Secondary,
    });
    rows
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

/// A conflict two devices left, its two sides, and the two ways to settle it.
fn conflict_group(library: &Library, host: &Host) -> Option<Group> {
    let conflicts = library.conflicts(&host.id);
    if conflicts.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    for conflict in &conflicts {
        let shown = |side: &Option<String>| side.clone().unwrap_or_else(|| "Deleted".into());
        rows.push(Row::Value {
            label: format!("{} · This Device", conflict.field),
            value: shown(&conflict.local),
        });
        rows.push(Row::Value {
            label: format!("{} · iCloud", conflict.field),
            value: shown(&conflict.remote),
        });
    }
    rows.push(Row::Note {
        text: "This host was changed on another device as well. Choose which to keep.".into(),
        tone: Tone::Warning,
    });
    rows.push(button("resolve-local", "Keep This Device’s"));
    rows.push(button("resolve-remote", "Use iCloud’s"));
    Some(Group { header: Some("Changed in Two Places".into()), rows })
}

#[cfg(test)]
mod tests {
    use cordis_desktop_core::library::{HostEdit, KeyChoice};
    use serde_json::json;

    use super::*;

    #[test]
    fn a_certificate_says_until_when_or_that_it_ran_out() {
        let at = |seconds| SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
        let info = |until: Option<u64>| cordis_core::ssh::CertificateInfo {
            key_id: "lab".into(),
            principals: Vec::new(),
            valid_after: at(0),
            valid_before: until.map(at),
        };
        assert_eq!(certificate_value(&info(None), at(100)), "No Expiry");
        assert!(certificate_value(&info(Some(200)), at(100)).starts_with("Until "));
        assert!(certificate_value(&info(Some(50)), at(100)).starts_with("Expired "));
    }

    struct NoKeychain;
    impl cordis_desktop_core::library::Keychain for NoKeychain {
        fn password(&self, _: &str) -> Result<Option<String>, String> {
            Ok(None)
        }
        fn credential(&self, _: &str) -> Result<Option<String>, String> {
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
            std::env::temp_dir().join(format!("cordis-host-page-{name}-{}", std::process::id()));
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
            method: Some(cordis_desktop_core::hosts::ConnectionMethod::Direct),
            jumps: None,
            tunnel: None,
        };
        let id = library.save(&edit, &NoKeychain).unwrap();
        (library, id, dir)
    }

    fn draft(library: &Library, id: &str) -> Draft {
        Draft::of(library.edit_of(id).unwrap(), String::new())
    }

    fn ids(page: &Page) -> Vec<String> {
        page.groups
            .iter()
            .flat_map(|group| &group.rows)
            .filter_map(|row| match row {
                Row::Button { id, .. }
                | Row::Choice { id, .. }
                | Row::Field { id, .. }
                | Row::Picker { id, .. }
                | Row::Command { id, .. }
                | Row::Link { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_host_is_one_page_that_edits_it_and_its_secret_starts_empty() {
        let (library, id, dir) = library("one-page");
        let draft = draft(&library, &id);
        let page = host_page(Some(&library), Some(&draft), &id, &HostForm::default(), None);
        assert_eq!(
            ids(&page),
            [
                "connection-method",
                "label",
                "address",
                "username",
                "port",
                "auth",
                "password",
                "identity",
                "confirmation",
                "tunnel-setup",
                "otp-seed",
                "otp-save",
                "authorize",
                "delete",
            ]
        );
        assert_eq!(page.subtitle, "ada@w.example");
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
    fn signing_in_with_a_key_offers_one_and_a_made_key_shows_its_public_half() {
        let (mut library, id, dir) = library("keyed");
        let mut keyless = draft(&library, &id);
        keyless.choose_key(true);
        let page = host_page(Some(&library), Some(&keyless), &id, &HostForm::default(), None);
        assert!(ids(&page).contains(&"create-key".to_owned()));
        library.generate_key(&id, &NoKeychain).unwrap();
        let keyed = draft(&library, &id);
        assert!(keyed.key, "a key made here signs in");
        let page = host_page(Some(&library), Some(&keyed), &id, &HostForm::default(), None);
        let shown = ids(&page);
        assert!(shown.contains(&"copy-public-key".to_owned()));
        assert!(!shown.contains(&"create-key".to_owned()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_conflict_shows_its_two_sides_first() {
        let (mut library, id, dir) = library("conflict");
        library
            .update(&NoKeychain, false, |state| {
                let mut record =
                    cordis_desktop_core::library::pair(state, "records", &id).cloned().unwrap();
                record["conflicts"] = json!({"label": {"local": "Im15Ig==", "remote": null}});
                cordis_desktop_core::library::set_pair(state, "records", &id, Some(record));
                Ok(())
            })
            .unwrap();
        let draft = draft(&library, &id);
        let page = host_page(
            Some(&library),
            Some(&draft),
            &id,
            &HostForm { serial: 4, ..HostForm::default() },
            None,
        );
        assert_eq!(page.key, format!("host-{id}-{}-0-4", draft.serial));
        assert!(ids(&page).starts_with(&["resolve-local".into(), "resolve-remote".into()]));
        let values: Vec<String> = page.groups[0]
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
        let route = |library: &Library| {
            let draft = draft(library, &id);
            let page = host_page(Some(library), Some(&draft), &id, &HostForm::default(), None);
            let ids = ids(&page);
            let at = ids.iter().position(|id| id.starts_with("tunnel-")).unwrap();
            ids[at..].to_vec()
        };
        assert!(route(&library).starts_with(&["tunnel-protect".into(), "tunnel-remove".into()]));
        let mut guarded = tunnel;
        guarded["accessAppID"] = "APP".into();
        library.set_tunnel(&id, Some(guarded), &NoKeychain).unwrap();
        assert_eq!(route(&library)[0], "tunnel-remove");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The way there is chosen first, and asks only for what it needs.
    #[test]
    fn new_host_asks_only_what_its_way_there_needs() {
        let shown = |method: ConnectionMethod| {
            let mut draft = Draft::blank();
            draft.edit.method = Some(method);
            ids(&new_host_page(Some(&draft), &[]))
        };
        assert_eq!(
            shown(ConnectionMethod::Direct),
            ["connection-method", "label", "address", "username", "port", "auth", "password"]
        );
        assert_eq!(
            shown(ConnectionMethod::JumpHosts),
            [
                "connection-method",
                "label",
                "address",
                "username",
                "port",
                "jump",
                "auth",
                "password"
            ]
        );
        assert_eq!(
            shown(ConnectionMethod::Tunnel),
            ["connection-method", "label", "tunnel", "username", "auth", "password"]
        );
    }

    #[test]
    fn a_published_tunnel_needs_only_its_hostname_and_ssh_user() {
        let mut draft = Draft::blank();
        draft.edit.method = Some(ConnectionMethod::Tunnel);
        draft.edit.username = "ada".into();
        draft.edit.tunnel = Some("https://ssh.example.org/path".into());
        assert!(!draft.can_save());
        draft.edit.tunnel = Some("ssh.example.org".into());
        let form = new_host_page(Some(&draft), &[]);
        assert!(form.buttons[1].enabled);
        let fields = ids(&form);
        assert!(fields.iter().any(|id| id == "tunnel"));
        assert!(
            !fields
                .iter()
                .any(|id| matches!(id.as_str(), "address" | "jump" | "port" | "tunnel-setup"))
        );
        let (mut library, _, dir) = library("published-tunnel");
        let id = library.save(&draft.edit, &NoKeychain).unwrap();
        let host = library.hosts().into_iter().find(|host| host.id == id).unwrap();
        assert_eq!(host.display_name(), "ssh.example.org");
        assert!(host.hostname.is_empty());
        assert_eq!(host.address(), "ada@ssh.example.org");
        assert!(host.route_problem().is_none());
        assert!(!host.allows_master());
        let saved = library.edit_of(&id).unwrap();
        assert_eq!(saved.method, Some(ConnectionMethod::Tunnel));
        let direct = Host { method: Some(ConnectionMethod::Direct), ..host };
        assert!(direct.route_problem().is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_new_host_adds_only_once_it_can_be_saved() {
        let mut draft = Draft::blank();
        let page = new_host_page(Some(&draft), &[]);
        assert!(!page.buttons[1].enabled);
        // Nothing typed: nothing said yet.
        assert!(!page.groups[0].rows.iter().any(|row| matches!(row, Row::Note { .. })));
        draft.edit.hostname = "h.example".into();
        let page = new_host_page(Some(&draft), &[]);
        assert!(page.groups[0].rows.iter().any(|row| matches!(
            row,
            Row::Note { text, .. } if text == "Enter the user to sign in as."
        )));
        draft.edit.username = "ada".into();
        assert!(new_host_page(Some(&draft), &[]).buttons[1].enabled);
    }
}
