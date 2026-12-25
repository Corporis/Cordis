//! Settings ▸ Network: how a tunnel finds its proxy, and the one it would
//! use now.

use cordis_desktop_core::cloudflare::admin::{Account, Device, Machine, shown_name};
use cordis_desktop_core::cloudflare::api::Health;
use cordis_desktop_core::hosts::Host;
use cordis_desktop_core::network::{Network, Proxy, Source};
use cordis_desktop_core::settings::Section;
use cordis_tunnel::{ProxyRules, ProxyServer};
use cordis_ui::{Group, Icon, Page, Row, RowAction, Tone};

/// A machine found in the account, taken into the library.
pub(in crate::settings_window) const ADOPT: &str = "cf-adopt:";
/// A machine's tunnel removed.
pub(in crate::settings_window) const DROP: &str = "cf-drop:";
/// A device's service token revoked.
pub(in crate::settings_window) const REVOKE: &str = "cf-revoke:";

/// What a proxy lookup gave: the proxy and where it came from, direct, or
/// why the address cannot be used.
pub(in crate::settings_window) type InUse = Result<Option<(ProxyServer, Source)>, String>;

/// The Cloudflare account a tunnel is made in: whether its API token is in
/// the keychain, what is being typed, and why the last try failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::settings_window) struct Cloudflare {
    pub(in crate::settings_window) saved: Result<bool, String>,
    pub(in crate::settings_window) draft: String,
    pub(in crate::settings_window) problem: Option<String>,
    /// A check of the token is under way.
    pub(in crate::settings_window) checking: bool,
    /// What the account holds: read once the page is shown with a token.
    pub(in crate::settings_window) inventory: Option<Result<Vec<Account>, String>>,
    /// The account is being read, or written.
    pub(in crate::settings_window) loading: bool,
    /// Sign-In Emails as typed and not saved.
    pub(in crate::settings_window) emails: Option<String>,
}

impl Default for Cloudflare {
    fn default() -> Self {
        Self {
            saved: Ok(false),
            draft: String::new(),
            problem: None,
            checking: false,
            inventory: None,
            loading: false,
            emails: None,
        }
    }
}

/// What the Access groups name things by: the library's hosts, and the
/// service tokens this device keeps.
pub(in crate::settings_window) struct Known<'a> {
    pub(in crate::settings_window) hosts: &'a [Host],
    pub(in crate::settings_window) here: &'a [String],
}

/// Which SSH client logs in. `openssh` is the system's `ssh` when this
/// machine has one that can share a connection, and it may read `~/.ssh`.
/// `fills` is whether a terminal here can be given what is saved.
pub(in crate::settings_window) fn ssh_group(
    network: &Network,
    openssh: Option<&str>,
    fills: bool,
) -> Group {
    use cordis_desktop_core::openssh::Engine;
    let kept = !cfg!(windows) && cordis_desktop_core::home::reachable().is_some();
    let engine =
        Engine::chosen(network.ssh.filter(|_| kept || openssh.is_some()), openssh.is_some());
    let mut rows = vec![Row::Picker {
        id: "ssh-client".into(),
        label: "SSH Client".into(),
        value: engine.label().into(),
    }];
    match openssh {
        Some(program) => {
            rows.push(Row::Value { label: "OpenSSH".into(), value: program.into() });
            rows.push(Row::Note {
                text: "Direct SSH can use OpenSSH. Jump hosts, tunnels and keys kept in the keychain use the built-in client."
                    .into(),
                tone: Tone::Secondary,
            });
        }
        None => rows.push(Row::Note {
            text: "OpenSSH is unavailable on this device.".into(),
            tone: Tone::Secondary,
        }),
    }
    if fills && openssh.is_some() {
        rows.push(Row::Toggle {
            id: "ssh-fill".into(),
            label: "Fill Saved Logins in Terminals".into(),
            symbol: None,
            on: network.fill,
            help: None,
        });
        rows.push(Row::Note {
            text: "An ssh command typed in a terminal on this Mac gets the password and one-time \
                   code saved for its host. Applies to new terminals."
                .into(),
            tone: Tone::Secondary,
        });
    }
    Group { header: Some("SSH".into()), rows }
}

/// The page: the proxy, the one a tunnel would use now, and the
/// Cloudflare account tunnels are made in. `in_use` is the lookup for a
/// tunnel now, done by the caller — it reads the environment and the
/// system's settings.
pub(in crate::settings_window) fn network_page(
    network: &Network,
    in_use: &InUse,
    cloudflare: &Cloudflare,
    _known: &Known<'_>,
) -> Page {
    let mut proxy = vec![Row::Picker {
        id: "proxy".into(),
        label: "Proxy".into(),
        value: network.proxy.label().into(),
    }];
    if let Proxy::Manual(address) = &network.proxy {
        proxy.push(Row::Field {
            id: "proxy-address".into(),
            label: "Address".into(),
            value: address.clone(),
            placeholder: "http://proxy.example.org:3128".into(),
            secure: false,
        });
    }
    proxy.push(Row::Value { label: "Tunnels Use".into(), value: shown(in_use) });
    if let Err(problem) = in_use {
        proxy.push(Row::Note { text: problem.clone(), tone: Tone::Danger });
    }
    proxy.push(Row::Note {
        text: "Only Cloudflare tunnels use the proxy. Hosts with an address are reached as ssh \
               reaches them."
            .into(),
        tone: Tone::Secondary,
    });
    let mut account = cloudflare_rows(cloudflare);
    if cloudflare.saved == Ok(true) {
        account.insert(
            1,
            Row::Link {
                id: "cloudflare".into(),
                title: "Sign-In, Machines and Devices".into(),
                icon: None,
                mark: None,
                help: None,
            },
        );
    }
    Page {
        key: "network".into(),
        title: Section::Network.title().into(),
        subtitle: String::new(),
        back: false,
        groups: vec![
            Group { header: Some("Proxy".into()), rows: proxy },
            Group { header: Some("Cloudflare".into()), rows: account },
        ],
        buttons: Vec::new(),
    }
}

/// Settings ▸ Network ▸ Cloudflare: who may sign in, the machines Cordis
/// made, and the devices let in to them — read from the account, so it is
/// what Cloudflare holds.
pub(in crate::settings_window) fn cloudflare_page(
    cloudflare: &Cloudflare,
    known: &Known<'_>,
) -> Page {
    let names: Vec<&str> = match &cloudflare.inventory {
        Some(Ok(accounts)) => accounts.iter().map(account_name).collect(),
        _ => Vec::new(),
    };
    Page {
        key: "cloudflare".into(),
        title: "Cloudflare Account".into(),
        subtitle: names.join(", "),
        back: true,
        groups: access_groups(cloudflare, known),
        buttons: Vec::new(),
    }
}

/// Who may sign in, the machines Cordis made, and the devices let in to
/// them.
fn access_groups(cloudflare: &Cloudflare, known: &Known<'_>) -> Vec<Group> {
    let accounts = match &cloudflare.inventory {
        None => {
            let text = if cloudflare.loading { "Reading the account…" } else { "" };
            return vec![Group {
                header: None,
                rows: vec![Row::Note { text: text.into(), tone: Tone::Secondary }],
            }];
        }
        Some(Err(problem)) => {
            return vec![Group {
                header: None,
                rows: vec![Row::Note { text: problem.clone(), tone: Tone::Danger }, refresh()],
            }];
        }
        Some(Ok(accounts)) => accounts,
    };
    let people: Vec<String> = accounts
        .iter()
        .filter_map(|a| a.access.as_ref().ok())
        .flat_map(|(_, people)| people.iter().cloned())
        .collect();
    let mut access = vec![
        Row::Field {
            id: "cf-emails".into(),
            label: "Allowed Emails".into(),
            value: cloudflare.emails.clone().unwrap_or_else(|| people.join(", ")),
            placeholder: "you@example.org".into(),
            secure: false,
        },
        Row::Button { id: "cf-emails-save".into(), title: "Save".into(), destructive: false },
        Row::Note {
            text: "These people can sign in from a browser, on a device without the API token."
                .into(),
            tone: Tone::Secondary,
        },
    ];
    for account in accounts {
        if let Err(problem) = &account.access {
            access.push(Row::Note {
                text: format!(
                    "{}: this API token can’t read Access. {problem}",
                    account_name(account)
                ),
                tone: Tone::Warning,
            });
        }
    }
    if cloudflare.loading {
        access.push(Row::Note { text: "Saving…".into(), tone: Tone::Secondary });
    }
    let machines: Vec<Row> = accounts
        .iter()
        .flat_map(|account| account.machines.iter())
        .map(|machine| machine_row(machine, known.hosts))
        .collect();
    let devices: Vec<Row> = accounts
        .iter()
        .filter_map(|account| account.access.as_ref().ok())
        .flat_map(|(devices, _)| devices.iter())
        .map(|device| device_row(device, known.here))
        .collect();
    let none = |what: &str| vec![Row::Note { text: what.into(), tone: Tone::Secondary }];
    let mut devices = if devices.is_empty() { none("No devices let in.") } else { devices };
    devices.push(refresh());
    vec![
        Group { header: Some("Browser Sign-In".into()), rows: access },
        Group {
            header: Some("Machines".into()),
            rows: if machines.is_empty() { none("No tunnels in this account.") } else { machines },
        },
        Group { header: Some("Devices".into()), rows: devices },
    ]
}

fn refresh() -> Row {
    Row::Button { id: "cf-refresh".into(), title: "Reload Account".into(), destructive: false }
}

fn account_name(account: &Account) -> &str {
    if account.name.is_empty() { &account.id } else { &account.name }
}

/// A tunnel: the host it is, or its name when no host is; where it goes
/// and whether its connector is up. One no host has can be taken in.
fn machine_row(machine: &Machine, hosts: &[Host]) -> Row {
    let host = hosts.iter().find(|host| {
        host.tunnel_account.as_deref() == Some(machine.account.as_str())
            && host.tunnel.is_some()
            && host.tunnel == machine.hostname
    });
    let health = match machine.health {
        Health::Healthy => "Connected",
        Health::Degraded => "Partly Connected",
        Health::Down => "Disconnected",
        Health::Inactive => "Never Connected",
    };
    let target = format!("{}:{}", machine.account, machine.id);
    let mut actions = Vec::new();
    if host.is_none() {
        actions.push(RowAction {
            id: format!("{ADOPT}{target}"),
            icon: Icon::Plus,
            help: "Add as a Host".into(),
            enabled: machine.hostname.is_some(),
        });
    }
    actions.push(RowAction {
        id: format!("{DROP}{target}"),
        icon: Icon::Trash,
        help: "Remove Tunnel…".into(),
        enabled: true,
    });
    let place = machine.hostname.as_deref().unwrap_or("No Hostname");
    Row::Detail {
        title: host.map_or_else(|| shown_name(&machine.name).to_owned(), Host::display_name),
        detail: format!("{place} · {health}"),
        actions,
    }
}

/// A device's service token: its name, this device's said so, and when it
/// runs out.
fn device_row(device: &Device, here: &[String]) -> Row {
    let name = shown_name(&device.name);
    let title =
        if here.contains(&device.id) { format!("{name} · This Device") } else { name.into() };
    let expires = device.expires.as_deref().and_then(|at| at.get(..10));
    Row::Detail {
        title,
        detail: expires.map_or_else(|| "Never Expires".into(), |day| format!("Expires {day}")),
        actions: vec![RowAction {
            id: format!("{REVOKE}{}:{}", device.account, device.id),
            icon: Icon::Trash,
            help: "Revoke Device…".into(),
            enabled: true,
        }],
    }
}

/// The API token a tunnel is made with: saved, or a field to save one.
fn cloudflare_rows(cloudflare: &Cloudflare) -> Vec<Row> {
    let mut rows = match &cloudflare.saved {
        Err(problem) => vec![Row::Note { text: problem.clone(), tone: Tone::Danger }],
        Ok(true) => vec![Row::Command {
            label: "API Token".into(),
            value: "Saved".into(),
            id: "cf-forget".into(),
            title: "Remove…".into(),
            destructive: true,
        }],
        Ok(false) => vec![
            Row::Field {
                id: "cf-token".into(),
                label: "API Token".into(),
                value: cloudflare.draft.clone(),
                placeholder: "Paste a token".into(),
                secure: true,
            },
            if cloudflare.checking {
                Row::Note { text: "Checking…".into(), tone: Tone::Secondary }
            } else {
                Row::Button { id: "cf-save".into(), title: "Save Token".into(), destructive: false }
            },
            Row::Note {
                text: "Needs Edit permission for Tunnel, DNS and Access.".into(),
                tone: Tone::Secondary,
            },
        ],
    };
    if let Some(problem) = &cloudflare.problem {
        rows.push(Row::Note { text: problem.clone(), tone: Tone::Danger });
    }
    rows
}

/// The proxy by its address and where it came from — never its password.
fn shown(in_use: &InUse) -> String {
    match in_use {
        Ok(None) => "Direct".into(),
        Ok(Some((server, source))) => {
            let from = match source {
                Source::Environment => "https_proxy",
                Source::System => "System",
                Source::Manual => "Manual",
            };
            format!("{} · {from}", server.describe())
        }
        Err(_) => "Unusable".into(),
    }
}

/// The lookup the page shows, for a tunnel host that matches no exception.
pub(in crate::settings_window) fn in_use(network: &Network) -> InUse {
    network.proxy_for(
        "tunnel.invalid",
        &ProxyRules::from_environment(),
        &cordis_desktop_core::network::system_rules,
    )
}

/// The page with an account read, for the snapshot tool.
#[cfg(feature = "snapshot")]
pub(in crate::settings_window) fn network_sample() -> Page {
    let machine = |id: &str, hostname: &str, health| Machine {
        account: "A".into(),
        id: id.into(),
        name: format!("cordis-{id}-1a2b3c"),
        health,
        hostname: Some(hostname.into()),
    };
    let device = |id: &str, name: &str| Device {
        account: "A".into(),
        id: id.into(),
        name: format!("cordis-{name}-1a2b3c"),
        expires: Some("2027-11-13T09:00:00Z".into()),
    };
    let cloudflare = Cloudflare {
        saved: Ok(true),
        inventory: Some(Ok(vec![Account {
            id: "A".into(),
            name: "Lab".into(),
            machines: vec![
                machine("gpu-box", "gpu.example.org", Health::Healthy),
                machine("old-node", "node.example.org", Health::Down),
            ],
            access: Ok((
                vec![device("S1", "studio"), device("S2", "laptop")],
                vec!["ada@example.org".into()],
            )),
        }])),
        ..Cloudflare::default()
    };
    let host = Host {
        id: "H".into(),
        label: "GPU Box".into(),
        tunnel: Some("gpu.example.org".into()),
        tunnel_account: Some("A".into()),
        ..Host::local()
    };
    let here = ["S1".to_owned()];
    let known = Known { hosts: std::slice::from_ref(&host), here: &here };
    cloudflare_page(&cloudflare, &known)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Known<'static> = Known { hosts: &[], here: &[] };

    fn rows(page: &Page) -> Vec<&Row> {
        page.groups.iter().flat_map(|group| &group.rows).collect()
    }

    #[test]
    fn openssh_is_the_client_when_it_is_here_and_nothing_was_chosen() {
        let value = |group: &Group| match &group.rows[0] {
            Row::Picker { value, .. } => value.clone(),
            _ => String::new(),
        };
        let fresh = Network::default();
        assert_eq!(value(&ssh_group(&fresh, Some("/usr/bin/ssh"), true)), "OpenSSH");
        assert_eq!(value(&ssh_group(&fresh, None, true)), "Built-in");
        let chosen = Network { ssh: Some(cordis_desktop_core::openssh::Engine::BuiltIn), ..fresh };
        assert_eq!(value(&ssh_group(&chosen, Some("/usr/bin/ssh"), true)), "Built-in");
    }

    #[test]
    fn the_address_field_is_there_only_for_manual() {
        let automatic = network_page(&Network::default(), &Ok(None), &Cloudflare::default(), &NONE);
        let address = |page: &Page| {
            rows(page)
                .iter()
                .any(|row| matches!(row, Row::Field { id, .. } if id == "proxy-address"))
        };
        assert!(!address(&automatic));
        let manual =
            Network { proxy: Proxy::Manual("http://p.lab:3128".into()), ..Network::default() };
        let page = network_page(&manual, &in_use(&manual), &Cloudflare::default(), &NONE);
        assert!(
            rows(&page)
                .iter()
                .any(|row| matches!(row, Row::Field { id, .. } if id == "proxy-address"))
        );
    }

    #[test]
    fn the_proxy_in_use_is_named_without_its_password() {
        let manual = Network {
            proxy: Proxy::Manual("http://me:secret@p.lab:3128".into()),
            ..Network::default()
        };
        let page = network_page(&manual, &in_use(&manual), &Cloudflare::default(), &NONE);
        let value = rows(&page).iter().find_map(|row| match row {
            Row::Value { label, value } if label == "Tunnels Use" => Some(value.clone()),
            _ => None,
        });
        assert_eq!(value.as_deref(), Some("p.lab:3128 · Manual"));

        let bad = Network { proxy: Proxy::Manual("socks5://p.lab".into()), ..Network::default() };
        let page = network_page(&bad, &in_use(&bad), &Cloudflare::default(), &NONE);
        assert!(rows(&page).iter().any(|row| matches!(row, Row::Note { tone: Tone::Danger, .. })));
        let off = Network { proxy: Proxy::Off, ..Network::default() };
        assert_eq!(shown(&in_use(&off)), "Direct");
    }

    #[test]
    fn machines_and_devices_are_what_the_account_holds() {
        let machine = |id: &str, hostname: &str| Machine {
            account: "A".into(),
            id: id.into(),
            name: format!("cordis-{id}-abc123"),
            health: Health::Healthy,
            hostname: Some(hostname.into()),
        };
        let device = Device {
            account: "A".into(),
            id: "S".into(),
            name: "cordis-studio-abc123".into(),
            expires: Some("2027-11-13T00:00:00Z".into()),
        };
        let cloudflare = Cloudflare {
            saved: Ok(true),
            inventory: Some(Ok(vec![Account {
                id: "A".into(),
                name: "Lab".into(),
                machines: vec![
                    machine("gpu", "gpu.example.org"),
                    machine("cpu", "cpu.example.org"),
                ],
                access: Ok((vec![device], vec!["ada@example.org".into()])),
            }])),
            ..Cloudflare::default()
        };
        let host = Host {
            id: "H".into(),
            label: "GPU Box".into(),
            tunnel: Some("gpu.example.org".into()),
            tunnel_account: Some("A".into()),
            ..Host::local()
        };
        let here = ["S".to_owned()];
        let page = cloudflare_page(
            &cloudflare,
            &Known { hosts: std::slice::from_ref(&host), here: &here },
        );
        let details: Vec<(String, Vec<String>)> = rows(&page)
            .iter()
            .filter_map(|row| match row {
                Row::Detail { title, actions, .. } => {
                    Some((title.clone(), actions.iter().map(|a| a.id.clone()).collect()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            details,
            [
                ("GPU Box".to_owned(), vec!["cf-drop:A:gpu".to_owned()]),
                ("cpu".to_owned(), vec!["cf-adopt:A:cpu".to_owned(), "cf-drop:A:cpu".to_owned()]),
                ("studio · This Device".to_owned(), vec!["cf-revoke:A:S".to_owned()]),
            ]
        );
        let emails = rows(&page).iter().find_map(|row| match row {
            Row::Field { id, value, .. } if id == "cf-emails" => Some(value.clone()),
            _ => None,
        });
        assert_eq!(emails.as_deref(), Some("ada@example.org"));
        let without = network_page(&Network::default(), &Ok(None), &Cloudflare::default(), &NONE);
        assert!(!rows(&without).iter().any(|row| matches!(row, Row::Detail { .. })));
        let linked = network_page(&Network::default(), &Ok(None), &cloudflare, &NONE);
        assert!(
            rows(&linked)
                .iter()
                .any(|row| matches!(row, Row::Link { id, .. } if id == "cloudflare"))
        );
    }
}
