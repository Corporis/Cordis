//! Settings ▸ Identities: the host list, a host's page, and its editor,
//! and the page any route is on.

use tether_desktop::hosts::Host;
use tether_desktop::library::{HostEdit, KeyChoice, Library};
use tether_desktop::settings::{Page as Route_, Route, Section};
use tether_desktop::ssh_config::abbreviate;
use tether_ui::{Footer, Group, Icon, Page, Row, RowAction, Tone};

use super::general::{appearance_page, general_page};
use super::host::host_page;
use super::security::security_page;
use crate::settings_window::draft::{CONFIRMATIONS, Draft, confirmation_choice};
use crate::settings_window::identity::HostForm;
use crate::settings_window::storage::files_page;

/// The page `route` is on.
pub(crate) fn page(library: Option<&Library>, draft: Option<&Draft>, route: &Route) -> Page {
    let section = route.section;
    match route.top() {
        None if section == Section::Identities => identities_page(library),
        None if section == Section::General => general_page("Ctrl+`", ""),
        None if section == Section::Appearance => appearance_page(),
        None if section == Section::Security => security_page(&Ok(Vec::new()), &[]),
        None if section == Section::Files => files_page(None),
        None if section == Section::Network => {
            let network = tether_desktop::network::Network::load();
            let known = super::Known { hosts: &[], here: &[] };
            super::network_page(&network, &super::in_use(&network), &Default::default(), &known)
        }
        None => Page {
            key: format!("{section:?}"),
            title: section.title().into(),
            subtitle: section.subtitle().into(),
            ..Page::default()
        },
        Some(Route_::Host(id)) => host_page(library, id, &HostForm::default(), None),
        Some(Route_::Edit(_) | Route_::NewHost) => {
            let hosts = library.map(Library::hosts).unwrap_or_default();
            editor_page(draft, &hosts)
        }
    }
}

/// `IdentitySettings` and the SSH configuration (`SyncSettings`).
fn identities_page(library: Option<&Library>) -> Page {
    let hosts = library.map(|l| l.hosts()).unwrap_or_default();
    let mut list: Vec<Row> = hosts
        .iter()
        .map(|host| {
            let problem = host.route_problem();
            Row::Link {
                id: host.id.clone(),
                title: host.label.clone(),
                icon: None,
                mark: Some(match problem {
                    None => (Icon::Check, Tone::Success),
                    Some(_) => (Icon::Warning, Tone::Warning),
                }),
                help: Some(problem.unwrap_or_else(|| "Ready".into())),
            }
        })
        .collect();
    list.push(Row::Link {
        id: "add".into(),
        title: "Add Host".into(),
        icon: Some(Icon::Plus),
        mark: None,
        help: None,
    });
    if let Some(problem) = library.and_then(|l| l.problem.clone()) {
        list.push(Row::Note { text: problem, tone: Tone::Danger });
    }
    Page {
        key: "identities".into(),
        title: Section::Identities.title().into(),
        subtitle: Section::Identities.subtitle().into(),
        back: false,
        groups: [
            Some(Group { header: None, rows: list }),
            Some(config_group(library, &hosts)),
            keys_group(library),
        ]
        .into_iter()
        .flatten()
        .collect(),
        buttons: Vec::new(),
    }
}

/// `SyncSettings`' SSH Configuration: the file, Import, and the hosts it
/// names that cannot be dialled from here.
fn config_group(library: Option<&Library>, hosts: &[Host]) -> Group {
    let location = tether_desktop::config_import::location();
    let mut config = vec![Row::Actions {
        label: "Configuration".into(),
        value: location.as_ref().map(|p| abbreviate(&p.to_string_lossy())).unwrap_or_default(),
        actions: vec![RowAction {
            id: "import".into(),
            icon: Icon::Import,
            help: "Import SSH Configuration".into(),
            enabled: library.is_some(),
        }],
    }];
    config.extend(hosts.iter().filter_map(|host| {
        Some(Row::Value { label: host.label.clone(), value: host.route_problem()? })
    }));
    Group { header: Some("SSH Configuration".into()), rows: config }
}

/// `SyncSettings`' SSH Keys: the hosts this device has no key for, and one
/// button that makes each its own. Only while there are any.
fn keys_group(library: Option<&Library>) -> Option<Group> {
    let missing = library?.keyless_hosts();
    if missing.is_empty() {
        return None;
    }
    let mut rows: Vec<Row> = missing
        .iter()
        .map(|host| Row::Value { label: host.label.clone(), value: host.address() })
        .collect();
    rows.push(Row::Button {
        id: "keys-create-all".into(),
        title: "Create SSH Keys".into(),
        destructive: false,
    });
    Some(Group { header: Some("SSH Keys".into()), rows })
}

/// `HostEditor`: address first, then the way there, then who you are,
/// then the secret.
fn editor_page(draft: Option<&Draft>, hosts: &[Host]) -> Page {
    let Some(draft) = draft else {
        return Page::default();
    };
    let edit = &draft.edit;
    let mut groups = vec![Group {
        header: None,
        rows: vec![
            field("address", "Address", &edit.hostname, "hostname or IP"),
            field("label", "Label", &edit.label, ""),
            field("port", "Port", &draft.port, ""),
        ],
    }];
    groups.push(Group { header: Some("Route".into()), rows: route_rows(edit, hosts) });
    if !draft.new {
        groups.push(Group { header: Some("Identity".into()), rows: identity_rows(edit) });
    }
    groups.push(Group { header: None, rows: secret_rows(draft) });
    let (title, subtitle, key) = editor_heading(draft);
    Page {
        key,
        title,
        subtitle,
        back: true,
        groups,
        buttons: vec![
            Footer { id: "cancel".into(), title: "Cancel".into(), default: false, enabled: true },
            Footer {
                id: "save".into(),
                title: if draft.new { "Add" } else { "Save" }.into(),
                default: true,
                enabled: draft.can_save(),
            },
        ],
    }
}

/// A text field of the editor's.
fn field(id: &str, label: &str, value: &str, placeholder: &str) -> Row {
    Row::Field {
        id: id.into(),
        label: label.into(),
        value: value.into(),
        placeholder: placeholder.into(),
        secure: false,
    }
}

/// How the host is reached besides its address: the jump hosts in front of
/// it, and a tunnel tried when neither reaches it (Decisions/0024).
fn route_rows(edit: &HostEdit, hosts: &[Host]) -> Vec<Row> {
    let jumps = edit.jumps.as_deref().unwrap_or_default();
    let shown = if jumps.is_empty() {
        "None".to_owned()
    } else {
        jumps
            .iter()
            .map(|id| {
                hosts.iter().find(|host| &host.id == id).map_or_else(
                    || "Missing Host".to_owned(),
                    tether_desktop::hosts::Host::display_name,
                )
            })
            .collect::<Vec<_>>()
            .join(" → ")
    };
    vec![
        Row::Picker { id: "jump".into(), label: "Jump Host".into(), value: shown },
        field("tunnel", "Tunnel", edit.tunnel.as_deref().unwrap_or(""), "ssh.example.org"),
    ]
}

/// The hosts that can stand in front of `edit`: every remote host but it.
pub(crate) fn jump_choices<'a>(edit: &HostEdit, hosts: &'a [Host]) -> Vec<&'a Host> {
    hosts.iter().filter(|host| !host.is_local() && Some(&host.id) != edit.id.as_ref()).collect()
}

/// A saved host's account identity, how it confirms, and its OTP challenge
/// when it has one.
fn identity_rows(edit: &HostEdit) -> Vec<Row> {
    let mut identity = vec![
        field("identity", "Account Identity", edit.identity.as_deref().unwrap_or(""), ""),
        Row::Picker {
            id: "confirmation".into(),
            label: "Confirmation".into(),
            value: CONFIRMATIONS[confirmation_choice(edit.confirmation.as_deref())].1.into(),
        },
    ];
    let otp = edit.original.as_ref().is_some_and(|(p, _)| p["authentication"]["otp"].is_object());
    if otp {
        identity.push(field("otp", "OTP Challenge", edit.otp_prompt.as_deref().unwrap_or(""), ""));
    }
    identity
}

/// Who logs in, and with a password or a key.
fn secret_rows(draft: &Draft) -> Vec<Row> {
    let edit = &draft.edit;
    let mut secret = vec![
        field("username", "Username", &edit.username, ""),
        Row::Choice {
            id: "auth".into(),
            options: vec![(Icon::Lock, "Password".into()), (Icon::KeyOutline, "Key".into())],
            selected: usize::from(draft.key),
        },
    ];
    if let Some(problem) = &draft.problem {
        secret.push(Row::Note { text: problem.clone(), tone: Tone::Danger });
    }
    if draft.key {
        let shown = match (&draft.picked, &edit.key) {
            (Some(_), _) | (_, KeyChoice::Keychain(_)) => "Stored on this device".to_owned(),
            (_, KeyChoice::File(path)) => abbreviate(path),
            _ => "Choose…".to_owned(),
        };
        secret.push(Row::Press { id: "key".into(), label: "Key".into(), value: shown });
        let has = draft.picked.is_some()
            || matches!(edit.key, KeyChoice::Keychain(_) | KeyChoice::File(_));
        if has {
            secret.push(Row::Button {
                id: "clear-key".into(),
                title: "Clear Key".into(),
                destructive: true,
            });
        }
    } else {
        secret.push(Row::Field {
            id: "password".into(),
            label: "Password".into(),
            value: draft.password.clone(),
            placeholder: String::new(),
            secure: true,
        });
    }
    secret
}

/// The editor's title, subtitle, and key.
fn editor_heading(draft: &Draft) -> (String, String, String) {
    if draft.new {
        return (
            "New Host".to_owned(),
            "Address, account, and secret".to_owned(),
            format!("new-{}", draft.serial),
        );
    }
    let edit = &draft.edit;
    let address = Host {
        hostname: edit.hostname.clone(),
        username: edit.username.clone(),
        port: edit.port,
        ..Host::local()
    }
    .address();
    let key = format!("edit-{}-{}", edit.id.clone().unwrap_or_default(), draft.serial);
    ("Edit Host".to_owned(), address, key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value_of(page: &Page, wanted: &str) -> Option<String> {
        page.groups.iter().flat_map(|group| &group.rows).find_map(|row| match row {
            Row::Picker { id, value, .. } if id == wanted => Some(value.clone()),
            _ => None,
        })
    }

    /// The host picker's "+" over an open New Host swaps the draft under the
    /// same route; the view keeps a page's fields by its key.
    #[test]
    fn a_draft_that_replaces_another_is_another_page() {
        let (first, second) = (Draft::blank(), Draft::blank());
        assert_ne!(editor_page(Some(&first), &[]).key, editor_page(Some(&second), &[]).key);
        assert_eq!(editor_page(Some(&first), &[]).key, editor_page(Some(&first), &[]).key);
        let edit = HostEdit { id: Some("A".into()), ..Draft::blank().edit };
        let (first, second) = (Draft::of(edit.clone(), String::new()), Draft::of(edit, "x".into()));
        assert_ne!(editor_page(Some(&first), &[]).key, editor_page(Some(&second), &[]).key);
    }

    #[test]
    fn the_route_shows_jump_hosts_by_name_and_offers_every_other_remote_host() {
        let host = |id: &str, label: &str| Host {
            id: id.into(),
            label: label.into(),
            hostname: format!("{id}.example"),
            ..Host::local()
        };
        let hosts = [Host::local(), host("B", "bastion"), host("C", "inner"), host("A", "box")];
        let mut edit = HostEdit { id: Some("A".into()), ..Draft::blank().edit };
        let shown = |edit: &HostEdit| {
            value_of(&editor_page(Some(&Draft::of(edit.clone(), String::new())), &hosts), "jump")
        };
        assert_eq!(shown(&edit).as_deref(), Some("None"));
        edit.jumps = Some(vec!["B".into(), "C".into()]);
        assert_eq!(shown(&edit).as_deref(), Some("bastion → inner"));
        edit.jumps = Some(vec!["gone".into()]);
        assert_eq!(shown(&edit).as_deref(), Some("Missing Host"));
        let offered: Vec<&str> =
            jump_choices(&edit, &hosts).iter().map(|h| h.id.as_str()).collect();
        assert_eq!(offered, ["B", "C"], "not this machine, and not the host itself");
    }

    #[test]
    fn the_confirmation_shown_is_the_one_the_host_gets() {
        let mut draft = Draft::of(Draft::blank().edit, String::new());
        let shown = |draft: &Draft| value_of(&editor_page(Some(draft), &[]), "confirmation");
        assert_eq!(shown(&draft).as_deref(), Some("Automatic"));
        draft.edit.confirmation = Some("confirmAuthentication".into());
        assert_eq!(shown(&draft).as_deref(), Some("Before Authentication"));
        draft.edit.confirmation = Some("somethingNewer".into());
        assert_eq!(shown(&draft).as_deref(), Some("Every Connection"));
    }
}
