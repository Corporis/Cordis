//! Settings ▸ Identities: the host list, and the page any route is on.

use cordis_desktop_core::hosts::Host;
use cordis_desktop_core::library::Library;
use cordis_desktop_core::settings::{Page as Route_, Route, Section};
use cordis_desktop_core::ssh_config::abbreviate;
use cordis_ui::{Group, Icon, Page, Row, Tone};

use super::general::{appearance_page, general_page};
use super::host::{authorize_page, host_page, new_host_page};
use super::security::security_page;
use crate::settings_window::draft::Draft;
use crate::settings_window::identity::HostForm;
use crate::settings_window::storage::files_page;

/// The page `route` is on.
pub(crate) fn page(library: Option<&Library>, draft: Option<&Draft>, route: &Route) -> Page {
    let section = route.section;
    match route.top() {
        None if section == Section::Identities => identities_page(library),
        None if section == Section::General => general_page("⌃`", ""),
        None if section == Section::Appearance => appearance_page(),
        None if section == Section::Security => security_page(&Ok(Vec::new()), &[]),
        None if section == Section::Files => files_page(None),
        None if section == Section::Network => {
            let network = cordis_desktop_core::network::Network::load();
            let known = super::Known { hosts: &[], here: &[] };
            super::network_page(&network, &super::in_use(&network), &Default::default(), &known)
        }
        None => {
            Page { key: format!("{section:?}"), title: section.title().into(), ..Page::default() }
        }
        Some(Route_::Host(id)) => host_page(library, draft, id, &HostForm::default(), None),
        Some(Route_::Authorize(id)) => authorize_page(library, id, &HostForm::default()),
        Some(Route_::NewHost | Route_::NewTunnelHost) => {
            let hosts = library.map(Library::hosts).unwrap_or_default();
            new_host_page(draft, &hosts)
        }
        Some(Route_::Cloudflare) => {
            super::cloudflare_page(&Default::default(), &super::Known { hosts: &[], here: &[] })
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
                // Only what needs looking at is marked.
                mark: problem.is_some().then_some((Icon::Warning, Tone::Warning)),
                help: problem,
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
    Page {
        key: "identities".into(),
        title: Section::Identities.title().into(),
        subtitle: String::new(),
        back: false,
        groups: [
            Some(Group { header: Some("Hosts".into()), rows: list }),
            keys_group(library),
            Some(config_group(library, &hosts)),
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
    let location = cordis_desktop_core::config_import::location();
    let path = location.as_ref().map(|p| abbreviate(&p.to_string_lossy())).unwrap_or_default();
    let mut rows = vec![if location.is_none() {
        // A Mac's sandbox, until the person chooses their home folder.
        Row::Command {
            label: "~/.ssh/config".into(),
            value: String::new(),
            id: crate::home_access::ALLOW.into(),
            title: "Allow Access…".into(),
            destructive: false,
        }
    } else if library.is_some() {
        Row::Command {
            label: path,
            value: String::new(),
            id: "import".into(),
            title: "Import".into(),
            destructive: false,
        }
    } else {
        Row::Value { label: path, value: String::new() }
    }];
    rows.extend(hosts.iter().filter_map(|host| {
        Some(Row::Value { label: host.label.clone(), value: host.route_problem()? })
    }));
    rows.push(Row::Note {
        text: "Import copies the hosts it names. Cordis never changes this file.".into(),
        tone: Tone::Secondary,
    });
    Group { header: Some("SSH Config".into()), rows }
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
        title: "Create Keys for All".into(),
        destructive: false,
    });
    Some(Group { header: Some("Hosts Without a Key".into()), rows })
}

#[cfg(test)]
mod tests {
    use cordis_desktop_core::library::HostEdit;

    use super::super::host::jump_choices;
    use super::*;
    use crate::settings_window::draft::{CONFIRMATIONS, confirmation_choice};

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
        assert_ne!(new_host_page(Some(&first), &[]).key, new_host_page(Some(&second), &[]).key);
        assert_eq!(new_host_page(Some(&first), &[]).key, new_host_page(Some(&first), &[]).key);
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
        let mut edit = HostEdit {
            id: Some("A".into()),
            method: Some(cordis_desktop_core::hosts::ConnectionMethod::JumpHosts),
            ..Draft::blank().edit
        };
        let shown = |edit: &HostEdit| {
            let mut draft = Draft::blank();
            draft.edit = edit.clone();
            value_of(&new_host_page(Some(&draft), &hosts), "jump")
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
        let shown = |raw: Option<&str>| CONFIRMATIONS[confirmation_choice(raw)].1;
        assert_eq!(shown(None), "Automatic");
        assert_eq!(shown(Some("confirmAuthentication")), "Before Authentication");
        assert_eq!(shown(Some("somethingNewer")), "Every Connection");
    }
}
