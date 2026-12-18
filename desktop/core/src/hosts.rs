//! The host library's hosts, as an `IdentitySnapshot` describes them.
//!
//! The library is `identity.sqlite` under Application Support, one JSON
//! snapshot per account scope, the active one named by `active-account`.
//! `library` reads and writes it; this is what a snapshot lists.
//! This machine is always first.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// The Mac `Host.localID`.
pub const LOCAL_ID: &str = "10CA1005-0000-4000-A000-000000000001";

/// This Mac over SSH: a sandboxed Mac app's shell could run none of the
/// person's own tools, so the Mac's own `sshd` (Remote Login) starts it.
/// Listed on a Mac, never kept in the library: on another device
/// `localhost` is another machine.
pub const THIS_MAC_ID: &str = "7415BAC0-0000-4000-A000-000000000002";

/// This Mac's own key, in this device's keychain under the device
/// credentials: let in from loopback only (`authorization::this_mac_script`).
pub const THIS_MAC_KEY: &str = "this-mac-key";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Host {
    pub id: String,
    pub label: String,
    pub hostname: String,
    pub port: u16,
    pub username: String,
    /// An `IdentityFile` bound on this device.
    pub key_path: Option<String>,
    /// A key kept in this device's keychain (`credentialSecretID`); offered alone.
    pub key_secret: Option<String>,
    /// Logs in as `ssh` does here with no `IdentityFile`: the default key files.
    pub default_keys: bool,
    /// The keychain item holding this host's saved password (`passwordID`).
    pub password_id: String,
    /// The one-time-code seed on this device, and the prompt it answers.
    pub otp: Option<Otp>,
    pub confirmation: Confirmation,
    pub requires_otp: bool,
    pub cross_device_otp: bool,
    /// The prompt a one-time code answers (`otpPrompt`), wherever the code
    /// comes from: this device's seed or the MFA Device's.
    pub otp_prompt: Option<String>,
    /// The library ids of the hosts this one is reached through, first to
    /// last (`jumpHosts`). Each logs in as itself (Decisions/0019).
    pub jumps: Vec<String>,
    pub method: Option<ConnectionMethod>,
    /// The hostname of the configured SSH-over-WebSocket tunnel.
    pub tunnel: Option<String>,
    /// The Cloudflare account the tunnel was made in (`tunnel.accountID`):
    /// the one this device's service token is sent to (Decisions/0026).
    pub tunnel_account: Option<String>,
    /// A conflict between devices' edits, resolved before it is dialled.
    pub problem: Option<String>,
    /// The public keys the host lets in for particular devices — its
    /// authorizations not removed, failed or being removed — as algorithm
    /// and key, no comment. A device whose own key is one of them logs in
    /// with it (Decisions/0035).
    pub device_keys: Vec<String>,
}

/// The single route chosen for a host profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionMethod {
    Direct,
    JumpHosts,
    Tunnel,
}

impl ConnectionMethod {
    pub const ALL: [Self; 3] = [Self::Direct, Self::JumpHosts, Self::Tunnel];

    pub fn label(self) -> &'static str {
        match self {
            Self::Direct => "Direct SSH",
            Self::JumpHosts => "SSH via Jump Host",
            Self::Tunnel => "Cloudflare Tunnel",
        }
    }

    pub fn from_profile(profile: &Value) -> Option<Self> {
        if let Some(method) = profile.get("connectionMethod") {
            return serde_json::from_value(method.clone()).ok();
        }
        // None chosen: the route the profile describes. A tunnel, or a proxy
        // the import could not follow, is a choice its owner makes.
        let unresolved_proxy = profile["unsupported"].as_array().is_some_and(|fields| {
            fields.iter().any(|field| matches!(field.as_str(), Some("proxyjump" | "proxycommand")))
        });
        if unresolved_proxy
            || profile["tunnel"]["hostname"].as_str().is_some_and(|name| !name.is_empty())
        {
            None
        } else if profile["jumpHosts"].as_array().is_some_and(|ids| !ids.is_empty()) {
            Some(Self::JumpHosts)
        } else {
            Some(Self::Direct)
        }
    }
}

/// A TOTP seed kept in this device's keychain, for exactly one prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Otp {
    pub secret: String,
    pub prompt: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmation {
    Automatic,
    Authentication,
    Connection,
}

impl Host {
    pub fn local() -> Self {
        Self {
            id: LOCAL_ID.into(),
            label: "localhost".into(),
            hostname: String::new(),
            port: 22,
            username: String::new(),
            key_path: None,
            key_secret: None,
            default_keys: true,
            password_id: LOCAL_ID.into(),
            otp: None,
            confirmation: Confirmation::Automatic,
            requires_otp: false,
            cross_device_otp: false,
            otp_prompt: None,
            jumps: Vec::new(),
            method: Some(ConnectionMethod::Direct),
            tunnel: None,
            tunnel_account: None,
            problem: None,
            device_keys: Vec::new(),
        }
    }

    pub fn is_local(&self) -> bool {
        self.id == LOCAL_ID
    }

    /// [`THIS_MAC_ID`]: an ordinary SSH host at `localhost`, logged in to
    /// as `user`, this account; with [`THIS_MAC_KEY`] once `keyed`, else
    /// the account's password.
    pub fn this_mac(user: &str, keyed: bool) -> Self {
        Self {
            id: THIS_MAC_ID.into(),
            label: "This Mac".into(),
            hostname: "localhost".into(),
            username: user.into(),
            password_id: THIS_MAC_ID.into(),
            key_secret: keyed.then(|| THIS_MAC_KEY.to_owned()),
            ..Self::local()
        }
    }

    pub fn is_this_mac(&self) -> bool {
        self.id == THIS_MAC_ID
    }

    /// This machine, either way it is reached: neither is the library's,
    /// shared with another device, or offered another route.
    pub fn is_this_machine(&self) -> bool {
        self.is_local() || self.is_this_mac()
    }

    /// The addresses to try, in order: the hostname may list several,
    /// comma-separated — a cluster's login nodes, or the LAN name before
    /// the public one. One that cannot be reached, or turns the login
    /// away before it starts, gives way to the next.
    pub fn addresses(&self) -> Vec<String> {
        self.hostname
            .split(',')
            .map(str::trim)
            .filter(|address| !address.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// This host at one of its [`addresses`](Self::addresses).
    /// A direct host that also names a tunnel: the host as dialled through
    /// it, still known by its first address, so the key it is checked
    /// against is the one pinned there.
    pub fn tunnel_fallback(&self) -> Option<Host> {
        let first = self.addresses().into_iter().next()?;
        (self.method == Some(ConnectionMethod::Direct) && self.tunnel.is_some())
            .then(|| Host { method: Some(ConnectionMethod::Tunnel), ..self.at(&first) })
    }

    pub fn at(&self, address: &str) -> Host {
        Host { hostname: address.to_owned(), ..self.clone() }
    }

    /// This host with `node` first among its addresses, when it is one of
    /// them: what a terminal that was on that node reconnects with, so the
    /// tmux it left there is found again.
    pub fn preferring(&self, node: Option<&str>) -> Host {
        let addresses = self.addresses();
        let Some(node) = node.filter(|node| addresses.iter().any(|address| address == node)) else {
            return self.clone();
        };
        let rest = addresses.iter().map(String::as_str).filter(|address| *address != node);
        let ordered: Vec<&str> = std::iter::once(node).chain(rest).collect();
        Host { hostname: ordered.join(","), ..self.clone() }
    }

    /// Reached over a Tailscale tailnet: a MagicDNS name, or an address in
    /// the range Tailscale gives out (100.64.0.0/10). Tailscale SSH may
    /// want no credential at all, so nothing is asked before dialling.
    pub fn on_tailnet(&self) -> bool {
        self.addresses().iter().any(|address| {
            let name = address.trim_end_matches('.').to_ascii_lowercase();
            name.ends_with(".ts.net")
                || name
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|ip| ip.octets()[0] == 100 && (ip.octets()[1] & 0xC0) == 64)
        })
    }

    /// Whether a ControlMaster the person's own `ssh` holds may carry this
    /// host's sessions. A one-time code does not stand in the way: the
    /// master already answered it, and the server asks nothing more of a
    /// session multiplexed on it. A confirmation, or an approval from
    /// another device, is a gate the person set on Cordis's own logins and
    /// stays one.
    pub fn allows_master(&self) -> bool {
        self.confirmation == Confirmation::Automatic
            && !self.cross_device_otp
            && self.method == Some(ConnectionMethod::Direct)
    }

    pub fn allows_reuse(&self) -> bool {
        self.confirmation != Confirmation::Connection
    }

    /// The name under which SSH verifies the server's host key. An existing
    /// host keeps its identity across routes. A tunnel-only host is known
    /// by its published hostname.
    pub fn ssh_hostname(&self) -> &str {
        if self.hostname.is_empty() && self.method == Some(ConnectionMethod::Tunnel) {
            self.tunnel.as_deref().unwrap_or_default()
        } else {
            &self.hostname
        }
    }

    /// The trimmed label, or the hostname.
    pub fn display_name(&self) -> String {
        let label = self.label.trim();
        if label.is_empty() { self.ssh_hostname().to_owned() } else { label.to_owned() }
    }

    /// `user@host`, with `:port` only when it is not 22.
    pub fn address(&self) -> String {
        let at = if self.username.is_empty() {
            self.ssh_hostname().to_owned()
        } else {
            format!("{}@{}", self.username, self.ssh_hostname())
        };
        if self.port == 22 { at } else { format!("{at}:{}", self.port) }
    }

    /// What this host needs resolved before it can be dialled
    /// (`connectionProblem`).
    pub fn route_problem(&self) -> Option<String> {
        self.problem.clone().or_else(|| match self.method {
            None => Some("Choose a connection method in host settings.".into()),
            Some(ConnectionMethod::Direct | ConnectionMethod::JumpHosts)
                if !self.is_local() && self.hostname.is_empty() =>
            {
                Some("Enter an SSH address in host settings.".into())
            }
            Some(ConnectionMethod::JumpHosts) if self.jumps.is_empty() => {
                Some("Choose a jump host in host settings.".into())
            }
            Some(ConnectionMethod::Tunnel) if self.tunnel.is_none() => {
                Some("Set a tunnel hostname in host settings.".into())
            }
            _ => None,
        })
    }

    /// The jump hosts, first to last, as `all` lists them. A hop that is no
    /// longer in the library, or one that is itself, is an error: dialling
    /// past it would reach the destination some other way than the one the
    /// person chose.
    pub fn chain(&self, all: &[Host]) -> Result<Vec<Host>, String> {
        self.jumps
            .iter()
            .map(|id| {
                if *id == self.id {
                    return Err("A host cannot be its own jump host.".to_owned());
                }
                all.iter()
                    .find(|host| host.id == *id && !host.is_local() && !host.hostname.is_empty())
                    .cloned()
                    .ok_or_else(|| {
                        "A configured jump host is missing or has no SSH address.".to_owned()
                    })
            })
            .collect()
    }
}

/// Where the app keeps its library on this machine.
pub fn library_path() -> Option<PathBuf> {
    crate::storage::support_dir().map(|dir| dir.join("identity.sqlite"))
}

/// The hosts in one `IdentitySnapshot`. A dictionary keyed by UUID is
/// written `[key, value, key, value, …]` (`library::pairs`); bindings are
/// keyed by credential, passwords by host.
pub fn hosts(snapshot: &Value) -> Vec<Host> {
    let pairs = |field: &str| crate::library::pairs(snapshot, field);
    let bindings = pairs("bindings");
    let passwords = pairs("passwordBindings");
    let authorizations = pairs("authorizations");
    let binding = |credential: &Value| -> Option<Value> {
        let id = credential["id"].as_str()?;
        bindings.iter().find(|(key, _)| key == id).map(|(_, binding)| binding.clone())
    };
    let text_of = |value: &Value| value.as_str().filter(|text| !text.is_empty()).map(str::to_owned);
    let mut hosts: Vec<Host> = pairs("records")
        .into_iter()
        .filter(|(_, record)| !record["deleted"].as_bool().unwrap_or(false))
        .filter_map(|(_, record)| {
            let profile = &record["profile"];
            let text = |key: &str| profile[key].as_str().unwrap_or_default().to_owned();
            let id = text("id");
            let hostname = text("hostname");
            let method = ConnectionMethod::from_profile(profile);
            if id.is_empty() || (hostname.is_empty() && method != Some(ConnectionMethod::Tunnel)) {
                return None;
            }
            let authentication = &profile["authentication"];
            let primary = binding(&authentication["primary"]);
            let otp = binding(&authentication["otp"]).and_then(|seed| {
                Some(Otp {
                    secret: text_of(&seed["secretID"])?,
                    prompt: text_of(&authentication["otpPrompt"])?,
                })
            });
            let jumps = profile["jumpHosts"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .map(|hop| {
                            hop.as_str().map(str::to_owned).unwrap_or_else(|| hop.to_string())
                        })
                        .collect()
                })
                .unwrap_or_default();
            let conflicted =
                record["conflicts"].as_object().is_some_and(|conflicts| !conflicts.is_empty());
            Some(Host {
                password_id: passwords
                    .iter()
                    .find(|(host, _)| *host == id)
                    .and_then(|(_, item)| text_of(item))
                    .unwrap_or_else(|| id.clone()),
                label: text("label"),
                hostname,
                port: profile["port"]
                    .as_u64()
                    .and_then(|port| u16::try_from(port).ok())
                    .unwrap_or(22),
                username: text("username"),
                key_path: primary.as_ref().and_then(|binding| text_of(&binding["keyPath"])),
                key_secret: primary.as_ref().and_then(|binding| text_of(&binding["secretID"])),
                default_keys: primary
                    .as_ref()
                    .is_some_and(|binding| binding["defaultKeys"].as_bool() == Some(true)),
                otp,
                confirmation: match authentication["confirmation"].as_str() {
                    None | Some("automatic") => Confirmation::Automatic,
                    Some("confirmAuthentication") => Confirmation::Authentication,
                    Some(_) => Confirmation::Connection,
                },
                requires_otp: !authentication["otp"].is_null(),
                cross_device_otp: !authentication["remoteApprovalDevice"].is_null(),
                otp_prompt: (!authentication["otp"].is_null())
                    .then(|| text_of(&authentication["otpPrompt"]))
                    .flatten(),
                method,
                jumps,
                tunnel: text_of(&profile["tunnel"]["hostname"]),
                tunnel_account: text_of(&profile["tunnel"]["accountID"]),
                problem: conflicted.then(|| "Resolve configuration conflict".to_owned()),
                device_keys: device_keys(&authorizations, &id),
                id,
            })
        })
        .collect();
    hosts.sort_by_key(|host| natural(&host.label));
    hosts
}

/// The keys `host`'s authorizations still let in.
fn device_keys(authorizations: &[(String, Value)], host: &str) -> Vec<String> {
    const GONE: [&str; 3] = ["revoked", "failed", "revocationPending"];
    authorizations
        .iter()
        .map(|(_, record)| record)
        .filter(|record| record["hostID"].as_str() == Some(host))
        .filter(|record| !record["state"].as_str().is_some_and(|state| GONE.contains(&state)))
        .filter_map(|record| record["publicKey"].as_str())
        .filter_map(|key| crate::library::authorization::key_material(key).ok())
        .collect()
}

/// Case-insensitive, with runs of digits compared as numbers: `web2` before `web10`.
fn natural(text: &str) -> Vec<(u8, String, u64)> {
    let mut keys = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() {
            let mut digits = String::new();
            while let Some(&d) = chars.peek().filter(|d| d.is_ascii_digit()) {
                digits.push(d);
                chars.next();
            }
            keys.push((0, String::new(), digits.parse().unwrap_or(u64::MAX)));
        } else {
            keys.push((1, c.to_lowercase().collect(), 0));
            chars.next();
        }
    }
    keys
}

/// `SSHConfig` default identities, in OpenSSH's order, that exist.
pub fn default_keys(home: &Path) -> Vec<PathBuf> {
    ["id_rsa", "id_ecdsa", "id_ecdsa_sk", "id_ed25519", "id_ed25519_sk", "id_dsa"]
        .iter()
        .map(|name| home.join(".ssh").join(name))
        .filter(|path| path.is_file())
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_hosts_device_keys_are_its_authorizations_still_letting_a_device_in() {
        const KEY: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBEOILKwkbrajRQD/LOQcME4Noz3Hx55wwFydCKG/0jXhB4eRC9LO6hWdR5Zh7xaDNgwNrxNm2gisiEgZRcsMssI=";
        let record = |host: &str, state: &str| json!({"hostID": host, "publicKey": format!("{KEY} phone"), "state": state});
        let authorizations: Vec<(String, Value)> = [
            record("H", "installed"),
            record("H", "awaitingAdministrator"),
            record("H", "revoked"),
            record("H", "revocationPending"),
            record("H", "failed"),
            record("other", "installed"),
        ]
        .into_iter()
        .enumerate()
        .map(|(at, record)| (at.to_string(), record))
        .collect();
        assert_eq!(device_keys(&authorizations, "H"), [KEY, KEY], "the comment dropped");
        assert!(device_keys(&authorizations, "none").is_empty());
    }

    fn snapshot() -> Value {
        json!({
            "records": [
                "A", {"deleted": false, "conflicts": {}, "profile": {"id": "A", "label": "web10", "hostname": "w10.example", "port": 22, "username": "ada", "jumpHosts": [],
                      "authentication": {"primary": {"id": "KA"}, "otp": {"id": "OA"}, "otpPrompt": "Verification code: "}}},
                "B", {"deleted": false, "profile": {"id": "B", "label": "", "hostname": "Web2.example", "port": 2222, "username": "ada", "jumpHosts": ["bastion"],
                      "tunnel": {"hostname": "web2.tunnel.example", "tunnelID": "t"},
                      "authentication": {"primary": {"id": "KB"}}}},
                "C", {"deleted": true, "profile": {"id": "C", "label": "gone", "hostname": "x", "port": 22, "username": "u", "jumpHosts": []}},
                "D", {"deleted": false, "conflicts": {"label": 1}, "profile": {"id": "D", "label": "web2", "hostname": "d", "port": 22, "username": "u", "jumpHosts": [],
                      "authentication": {"primary": {"id": "KD"}}}}
            ],
            "bindings": ["KA", {"credentialID": "KA", "keyPath": "~/.ssh/work"}, "OA", {"credentialID": "OA", "secretID": "S1"},
                         "KB", {"credentialID": "KB", "secretID": "S2"}, "KD", {"credentialID": "KD", "defaultKeys": true}],
            "passwordBindings": ["A", "P1"]
        })
    }

    #[test]
    fn the_library_lists_live_hosts_by_label_with_their_credentials() {
        let hosts = hosts(&snapshot());
        // By label, digits as numbers; an empty label first.
        assert_eq!(hosts.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), ["B", "D", "A"]);
        let (b, d, a) = (&hosts[0], &hosts[1], &hosts[2]);
        assert_eq!(a.key_path.as_deref(), Some("~/.ssh/work"));
        assert_eq!(a.password_id, "P1");
        assert_eq!(a.otp, Some(Otp { secret: "S1".into(), prompt: "Verification code: ".into() }));
        assert_eq!(b.key_secret.as_deref(), Some("S2"));
        assert_eq!(b.password_id, "B");
        assert!(d.default_keys);
        assert_eq!(b.address(), "ada@Web2.example:2222");
        assert_eq!(a.address(), "ada@w10.example");
        assert_eq!(b.jumps, ["bastion"]);
        assert_eq!(b.tunnel.as_deref(), Some("web2.tunnel.example"));
        assert_eq!(a.tunnel, None);
        assert!(b.route_problem().unwrap().contains("Choose a connection method"));
        assert_eq!(d.route_problem().as_deref(), Some("Resolve configuration conflict"));
        assert!(a.route_problem().is_none());
        assert_eq!(a.otp_prompt.as_deref(), Some("Verification code: "));
        assert_eq!(b.otp_prompt, None);
    }

    /// A code another device answers has its prompt here, with no seed bound.
    #[test]
    fn a_code_from_another_device_keeps_its_prompt() {
        let snapshot = json!({"records": ["R", {"profile": {"id": "R", "label": "r", "hostname": "r", "port": 22,
            "username": "u", "authentication": {"otp": {"id": "OR"}, "otpPrompt": "Code: ",
            "remoteApprovalDevice": "P1"}}}]});
        let host = &hosts(&snapshot)[0];
        assert!(host.cross_device_otp && host.otp.is_none());
        assert_eq!(host.otp_prompt.as_deref(), Some("Code: "));
    }

    #[test]
    fn the_library_file_is_read_through_its_active_scope() {
        let dir = std::env::temp_dir().join(format!("cordis-library-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("identity.sqlite");
        let _ = std::fs::remove_file(&path);
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute("CREATE TABLE state (scope TEXT PRIMARY KEY, value BLOB NOT NULL)", []).unwrap();
        db.execute("INSERT INTO state VALUES ('active-account', ?1)", [b"\"local\"".to_vec()])
            .unwrap();
        db.execute(
            "INSERT INTO state VALUES ('local', ?1)",
            [serde_json::to_vec(&snapshot()).unwrap()],
        )
        .unwrap();
        drop(db);
        assert_eq!(crate::library::Library::open(&path).unwrap().hosts().len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_direct_host_with_a_tunnel_falls_back_to_it_as_itself() {
        let host = Host {
            hostname: "studio.local, studio.ts.net".into(),
            method: Some(ConnectionMethod::Direct),
            tunnel: Some("handoff.example.com".into()),
            ..Host::local()
        };
        let through = host.tunnel_fallback().expect("a tunnel");
        assert_eq!(through.method, Some(ConnectionMethod::Tunnel));
        assert_eq!(through.ssh_hostname(), "studio.local");
        assert_eq!(through.route_problem(), None);
        let no_tunnel = Host { tunnel: None, ..host.clone() };
        assert_eq!(no_tunnel.tunnel_fallback(), None);
        let tunnelled = Host { method: Some(ConnectionMethod::Tunnel), ..host };
        assert_eq!(tunnelled.tunnel_fallback(), None, "already its route");
    }

    #[test]
    fn a_hostname_may_list_addresses_to_try_in_order() {
        let host = Host { hostname: "uan01.lumi.fi, uan02.lumi.fi,,".into(), ..Host::local() };
        assert_eq!(host.addresses(), ["uan01.lumi.fi", "uan02.lumi.fi"]);
        assert_eq!(host.at("uan02.lumi.fi").hostname, "uan02.lumi.fi");
        assert_eq!(host.at("uan02.lumi.fi").id, host.id);
        assert_eq!(
            host.preferring(Some("uan02.lumi.fi")).addresses(),
            ["uan02.lumi.fi", "uan01.lumi.fi"]
        );
        assert_eq!(host.preferring(Some("elsewhere")).hostname, host.hostname);
        assert_eq!(host.preferring(None).hostname, host.hostname);
        let one = Host { hostname: "lumi.csc.fi".into(), ..Host::local() };
        assert_eq!(one.addresses(), ["lumi.csc.fi"]);
    }

    #[test]
    fn a_tailnet_host_is_known_by_its_name_or_its_address() {
        let at = |hostname: &str| Host { hostname: hostname.into(), ..Host::local() };
        assert!(at("mac.tail1234.ts.net").on_tailnet());
        assert!(at("MAC.tail1234.TS.NET.").on_tailnet());
        assert!(at("100.101.102.103").on_tailnet());
        assert!(at("100.127.0.1").on_tailnet());
        assert!(!at("100.128.0.1").on_tailnet());
        assert!(!at("100.63.0.1").on_tailnet());
        assert!(!at("lumi.csc.fi").on_tailnet());
        assert!(!at("ts.net.example").on_tailnet());
    }

    #[test]
    fn a_chain_is_the_library_hosts_its_jumps_name_in_order() {
        let host = |id: &str, jumps: &[&str]| Host {
            id: id.into(),
            hostname: format!("{id}.example"),
            jumps: jumps.iter().map(|jump| (*jump).to_owned()).collect(),
            ..Host::local()
        };
        let all = [host("outer", &[]), host("inner", &[]), host("box", &["outer", "inner"])];
        let chain = all[2].chain(&all).unwrap();
        assert_eq!(chain.iter().map(|hop| hop.id.as_str()).collect::<Vec<_>>(), ["outer", "inner"]);
        assert!(all[0].chain(&all).unwrap().is_empty());

        let missing = host("box", &["gone"]);
        assert!(missing.chain(&all).is_err());
        let itself = host("box", &["box"]);
        assert!(itself.chain(&all).is_err());
        let local = host("box", &[LOCAL_ID]);
        assert!(local.chain(&[Host::local()]).is_err(), "this machine is not a jump host");
    }

    #[test]
    fn this_machine_is_named_localhost() {
        let local = Host::local();
        assert!(local.is_local());
        let mac = Host::this_mac("ada", false);
        assert!(mac.is_this_mac() && mac.is_this_machine() && !mac.is_local());
        assert_eq!(mac.key_secret, None);
        assert_eq!(Host::this_mac("ada", true).key_secret.as_deref(), Some(THIS_MAC_KEY));
        assert_eq!(
            (mac.hostname.as_str(), mac.username.as_str(), mac.port),
            ("localhost", "ada", 22)
        );
        assert_eq!(mac.method, Some(ConnectionMethod::Direct));
        assert_eq!(local.display_name(), "localhost");
    }
}
