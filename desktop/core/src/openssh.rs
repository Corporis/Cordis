//! Which SSH client logs in: the system's OpenSSH, or the built-in one.
//!
//! Direct SSH can use OpenSSH with a control socket specific to the direct
//! route. The desktop's built-in client also supports jump chains and tunnels.

use std::path::{Path, PathBuf};

use crate::hosts::Host;

use sha2::{Digest, Sha256};

/// Where a master this app starts keeps its socket, before the name
/// [`with_own_socket`] derives from the route.
///
/// Sandboxed (`crate::sandbox`), when `$HOME` is the app's container, not
/// the person's home (`crate::home`), it is the
/// container's `ssh` folder: the App Sandbox
/// binds and connects a Unix socket only inside the container, never in
/// `~/.ssh`, not even with the home folder granted (measured on macOS 27:
/// `bind` and `connect` both fail with `EPERM`). Elsewhere it is `~/.ssh`,
/// which OpenSSH documents for it. Short either way: a Unix socket path is
/// limited to 104 bytes on a Mac, and `ssh` adds 17 to it while it binds.
///
/// Not `%C`: that hashes this machine's hostname too, which a Mac changes
/// with the network it joins. A master started before the change keeps the
/// old name, every `ssh` after looks for the new one, misses, and logs in
/// afresh — which `BatchMode` refuses (keyboard-interactive, a key with a
/// passphrase), so tmux, files and ports fail while the shell still works.
pub fn own_socket_stem() -> Option<PathBuf> {
    let sandboxed = crate::sandbox::active();
    let home = if sandboxed { dirs::home_dir() } else { crate::home::folder() };
    Some(socket_stem(sandboxed, &home?))
}

/// The folder a stem's sockets are made in, which must exist before `ssh`
/// binds: the stem itself when it ends in a separator (the container's
/// `ssh/`), else the folder its name starts in (`~/.ssh/cordis-direct-`).
pub fn socket_folder(stem: &Path) -> Option<&Path> {
    if stem.as_os_str().to_string_lossy().ends_with(std::path::MAIN_SEPARATOR) {
        Some(stem)
    } else {
        stem.parent()
    }
}

/// `home` is the container's when `sandboxed`, else the person's.
fn socket_stem(sandboxed: bool, home: &Path) -> PathBuf {
    if sandboxed { home.join("ssh").join("") } else { home.join(".ssh").join("cordis-direct-") }
}

/// How long a master this app started, under a configuration that keeps
/// none, stays after its last session.
pub const IDLE_SECONDS: u64 = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    /// The system's `ssh`, sharing one connection per host.
    OpenSsh,
    /// The client built into this app.
    BuiltIn,
}

impl Engine {
    pub const ALL: [Engine; 2] = [Engine::OpenSsh, Engine::BuiltIn];

    pub fn label(self) -> &'static str {
        match self {
            Engine::OpenSsh => "OpenSSH",
            Engine::BuiltIn => "Built-in",
        }
    }

    /// How `network.json` writes it.
    pub fn key(self) -> &'static str {
        match self {
            Engine::OpenSsh => "openssh",
            Engine::BuiltIn => "builtin",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|engine| engine.key() == key)
    }

    /// The client that logs in: the one chosen, or OpenSSH when nothing
    /// is chosen and this machine has it. An explicit choice is kept.
    pub fn chosen(saved: Option<Engine>, available: bool) -> Engine {
        saved.unwrap_or(if available { Engine::OpenSsh } else { Engine::BuiltIn })
    }
}

/// The client that logs in now: Settings ▸ Network's choice, or OpenSSH
/// when nothing is chosen and this machine has it. Never OpenSSH while the
/// home folder may not be read: its configuration, keys and sockets are in
/// `~/.ssh`.
pub fn current() -> Engine {
    if cfg!(windows) || crate::home::reachable().is_none() {
        return Engine::BuiltIn;
    }
    let saved = crate::network::Network::load().ssh;
    Engine::chosen(saved, available(&cordis_core::SshClient::system_program()))
}

/// Whether this machine has an OpenSSH that can share a connection.
/// `program` is the one the SDK would run (`SshClient::system_program`).
pub fn available(program: &str) -> bool {
    if !cfg!(unix) {
        // Windows's OpenSSH has no ControlMaster: nothing would be shared.
        return false;
    }
    let path = std::path::Path::new(program);
    if path.is_absolute() {
        return path.is_file();
    }
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// What reaches a host with `ssh`: the target and the options before it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub target: String,
    pub args: Vec<String>,
}

/// Where `ssh -G` says a target goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub hostname: String,
    pub user: String,
    pub port: u16,
    pub control_path: bool,
}

/// Why OpenSSH cannot log in to `host` for this app, if it cannot: the
/// way in is one only this app knows. `jumps` are the hosts it is reached
/// through, first to last.
pub fn unsupported(host: &Host, jumps: &[Host]) -> Option<&'static str> {
    if host.method == Some(crate::hosts::ConnectionMethod::Tunnel) {
        return Some("a Cloudflare tunnel");
    }
    if host.key_secret.is_some() {
        return Some("a key kept in the keychain");
    }
    if jumps.iter().any(|jump| jump.key_secret.is_some()) {
        return Some("a jump host with a key kept in the keychain");
    }
    None
}

/// The host's label, when the configuration resolves it to this host: the
/// stanza then decides everything — keys, ProxyJump, ControlPath — as it
/// does for `ssh` typed in a terminal, and that terminal shares the master.
pub fn alias_fits(host: &Host, resolved: &Resolved) -> bool {
    resolved.hostname.eq_ignore_ascii_case(&host.hostname)
        && resolved.port == host.port
        && (host.username.is_empty() || resolved.user == host.username)
}

/// The host in the library a command typed as `target` leads to: the one
/// saved under that address, port and user, and by its label when several
/// are. `None` when none is, or it cannot be told which.
pub fn named<'a>(hosts: &'a [Host], target: &str, resolved: &Resolved) -> Option<&'a Host> {
    let fits: Vec<&Host> = hosts
        .iter()
        .filter(|host| !host.is_this_machine())
        .filter(|host| {
            host.addresses()
                .into_iter()
                .any(|hostname| alias_fits(&Host { hostname, ..(*host).clone() }, resolved))
        })
        .collect();
    match fits.as_slice() {
        [only] => Some(only),
        several => {
            let mut labelled = several.iter().filter(|host| host.label.trim() == target);
            labelled.next().filter(|_| labelled.next().is_none()).copied()
        }
    }
}

/// The host spelled out, for one the configuration does not name. `hops`
/// are its jump hosts as `-J` takes them ([`jump_spec`], or an alias).
pub fn explicit(host: &Host, hops: &[String]) -> Plan {
    let mut args = vec!["-p".to_owned(), host.port.to_string()];
    if !host.username.is_empty() {
        args.extend(["-l".to_owned(), host.username.clone()]);
    }
    if let Some(key) = &host.key_path {
        // That key alone: an agent holding many (1Password, Bitwarden)
        // would otherwise offer each until MaxAuthTries ends the login.
        // The file may be the agent key's `.pub`; ssh signs with the agent.
        args.extend([
            "-i".to_owned(),
            key.clone(),
            "-o".to_owned(),
            "IdentitiesOnly=yes".to_owned(),
        ]);
    }
    Plan { target: host.hostname.clone(), args: with_hops(args, hops) }
}

/// A target the configuration names, through `hops` when it has them.
pub fn aliased(host: &Host, hops: &[String]) -> Plan {
    Plan { target: host.label.trim().to_owned(), args: with_hops(Vec::new(), hops) }
}

fn with_hops(mut args: Vec<String>, hops: &[String]) -> Vec<String> {
    if !hops.is_empty() {
        args.extend(["-J".to_owned(), hops.join(",")]);
    }
    args
}

/// The options that give a target a socket of its own at `stem`
/// ([`own_socket_stem`]): without one nothing is shared, not even between
/// tabs. The name is the route's — the target and every option before
/// it — so it is the same after a relaunch and after this machine's
/// hostname changes, and differs between routes.
pub fn with_own_socket(plan: Plan, stem: &Path) -> Plan {
    let mut route = Sha256::new();
    for part in std::iter::once(&plan.target).chain(&plan.args) {
        route.update(part.as_bytes());
        route.update([0]);
    }
    let name: String =
        route.finalize()[..ROUTE_BYTES].iter().map(|byte| format!("{byte:02x}")).collect();
    // `ssh` expands `%` in a ControlPath, and splits an option at a space
    // outside quotes.
    let path = format!("{}{name}", stem.to_string_lossy()).replace('%', "%%");
    let path = if path.contains(char::is_whitespace) { format!("\"{path}\"") } else { path };
    let mut args = plan.args;
    args.extend(["-o".to_owned(), format!("ControlPath={path}")]);
    Plan { target: plan.target, args }
}

/// How much of the route's hash names its socket: 64 bits tell a
/// machine's routes apart, and leave the container's path room for a long
/// account name under the 104-byte limit.
const ROUTE_BYTES: usize = 8;

/// A jump host as `-J` takes one when the configuration does not name
/// it: `user@host:port`. Its key cannot go with it — `-J` takes none — so
/// a hop with a key file of its own is reached by its alias or not at all.
pub fn jump_spec(jump: &Host) -> String {
    let mut spec = String::new();
    if !jump.username.is_empty() {
        spec.push_str(&jump.username);
        spec.push('@');
    }
    spec.push_str(&jump.hostname);
    if jump.port != 22 {
        spec.push(':');
        spec.push_str(&jump.port.to_string());
    }
    spec
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(label: &str, hostname: &str, port: u16, user: &str) -> Host {
        Host {
            id: label.into(),
            label: label.into(),
            hostname: hostname.into(),
            port,
            username: user.into(),
            ..Host::local()
        }
    }

    #[test]
    fn openssh_is_chosen_when_nothing_was_and_it_is_here() {
        assert_eq!(Engine::chosen(None, true), Engine::OpenSsh);
        assert_eq!(Engine::chosen(None, false), Engine::BuiltIn);
        assert_eq!(Engine::chosen(Some(Engine::BuiltIn), true), Engine::BuiltIn);
        // A saved choice still applies when the executable is missing.
        assert_eq!(Engine::chosen(Some(Engine::OpenSsh), false), Engine::OpenSsh);
        for engine in Engine::ALL {
            assert_eq!(Engine::from_key(engine.key()), Some(engine));
        }
    }

    #[test]
    fn a_label_the_configuration_resolves_to_the_host_is_the_target() {
        let lab = host("Arrhenius", "arrhenius3.hpc.example.se", 22, "ada");
        let resolved = Resolved {
            hostname: "arrhenius3.hpc.example.se".into(),
            user: "ada".into(),
            port: 22,
            control_path: true,
        };
        assert!(alias_fits(&lab, &resolved));
        assert!(!alias_fits(&host("Arrhenius", "other.example", 22, "ada"), &resolved));
        assert!(!alias_fits(
            &host("Arrhenius", "arrhenius3.hpc.example.se", 2222, "ada"),
            &resolved
        ));
        assert!(!alias_fits(&host("Arrhenius", "arrhenius3.hpc.example.se", 22, "bob"), &resolved));
    }

    #[test]
    fn a_typed_command_names_the_one_host_it_leads_to() {
        let to = |hostname: &str, user: &str| Resolved {
            hostname: hostname.into(),
            user: user.into(),
            port: 22,
            control_path: false,
        };
        let hosts = [
            Host::local(),
            host("Cluster", "one.example.org, two.example.org", 22, "ada"),
            host("Work", "lab.example.org", 22, "ada"),
            host("Home", "lab.example.org", 22, "ada"),
        ];
        let label = |target: &str, resolved: &Resolved| {
            named(&hosts, target, resolved).map(|host| host.label.clone())
        };
        assert_eq!(label("two", &to("TWO.example.org", "ada")), Some("Cluster".into()));
        assert_eq!(label("two", &to("two.example.org", "bob")), None);
        assert_eq!(label("x", &to("evil.example.org", "ada")), None);
        assert_eq!(label("Cluster", &to("evil.example.org", "ada")), None);
        // Two logins at one address: the label says which, or nobody does.
        assert_eq!(label("Home", &to("lab.example.org", "ada")), Some("Home".into()));
        assert_eq!(label("lab", &to("lab.example.org", "ada")), None);
        assert_eq!(label("localhost", &to("", "ada")), None);
    }

    #[test]
    fn a_host_the_configuration_does_not_name_is_spelled_out() {
        let mut gpu = host("Lab GPU", "10.0.0.4", 2222, "ada");
        gpu.key_path = Some("~/.ssh/id_lab".into());
        let gate = host("gate", "gate.example.org", 22, "ada");
        let plan = explicit(&gpu, &[jump_spec(&gate)]);
        assert_eq!(plan.target, "10.0.0.4");
        assert_eq!(
            plan.args,
            [
                "-p",
                "2222",
                "-l",
                "ada",
                "-i",
                "~/.ssh/id_lab",
                "-o",
                "IdentitiesOnly=yes",
                "-J",
                "ada@gate.example.org"
            ]
        );
        assert_eq!(aliased(&gpu, &["gate".into()]).args, ["-J", "gate"]);
        assert_eq!(aliased(&gpu, &[]).target, "Lab GPU");
        assert_eq!(jump_spec(&host("g", "g.example", 2200, "")), "g.example:2200");
        let stem = Path::new("/Users/ada/.ssh/cordis-direct-");
        let shared = with_own_socket(plan.clone(), stem);
        assert_eq!(shared.args[..plan.args.len()], plan.args[..]);
        assert_eq!(shared.args[shared.args.len() - 2], "-o");
        let socket = &shared.args[shared.args.len() - 1];
        let name = socket.strip_prefix("ControlPath=/Users/ada/.ssh/cordis-direct-").unwrap();
        assert_eq!(name.len(), 16);
        assert!(name.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    /// Sandboxed, the socket is in the container: the sandbox refuses a
    /// socket anywhere else. It fits the Mac's limit with what `ssh` adds.
    #[test]
    fn a_sandboxed_app_s_socket_is_in_its_container_and_fits() {
        let person = Path::new("/Users/ada");
        assert_eq!(socket_stem(false, person), Path::new("/Users/ada/.ssh/cordis-direct-"));
        let container =
            Path::new("/Users/a-long-account-name/Library/Containers/Roy-Kid.Cordis/Data");
        let stem = socket_stem(true, container);
        assert!(stem.starts_with(container));
        // The folder `ssh` binds in is made first: the container's own, not
        // the container (whose `ssh/` a parent would skip).
        assert_eq!(socket_folder(&stem), Some(container.join("ssh").as_path()));
        assert_eq!(
            socket_folder(Path::new("/Users/ada/.ssh/cordis-direct-")),
            Some(Path::new("/Users/ada/.ssh"))
        );
        let plan = with_own_socket(explicit(&host("lab", "10.0.0.4", 22, "ada"), &[]), &stem);
        let socket = plan.args.last().unwrap().strip_prefix("ControlPath=").unwrap();
        assert!(socket.starts_with(&*container.to_string_lossy()));
        assert!(socket.len() + ".XXXXXXXXXXXXXXXX".len() < 104, "{socket}");
        let odd = with_own_socket(Plan { target: "x".into(), args: vec![] }, Path::new("/U/a b%/"));
        assert!(odd.args[1].starts_with("ControlPath=\"/U/a b%%/"), "{}", odd.args[1]);
    }

    /// `%C` hashes this machine's hostname, which a Mac changes with its
    /// network; a master started before the change was never found again.
    #[test]
    fn a_route_s_socket_is_named_by_the_route_alone() {
        let socket = |plan: Plan| {
            with_own_socket(plan, Path::new("/Users/ada/.ssh/cordis-direct-"))
                .args
                .last()
                .cloned()
                .unwrap()
        };
        let lab = explicit(&host("lab", "10.0.0.4", 22, "ada"), &[]);
        assert_eq!(socket(lab.clone()), socket(lab.clone()));
        assert!(!socket(lab.clone()).contains('%'), "no token ssh expands per machine");
        assert_ne!(socket(lab), socket(explicit(&host("lab", "10.0.0.4", 22, "bob"), &[])));
        let split = Plan { target: "a".into(), args: vec!["bc".into()] };
        let joined = Plan { target: "ab".into(), args: vec!["c".into()] };
        assert_ne!(socket(split), socket(joined));
    }

    #[test]
    fn a_way_in_only_this_app_knows_stays_with_the_built_in_client() {
        let plain = host("lab", "lab", 22, "ada");
        assert_eq!(unsupported(&plain, &[]), None);
        let tunnelled = Host {
            method: Some(crate::hosts::ConnectionMethod::Tunnel),
            tunnel: Some("ssh.example.org".into()),
            ..plain.clone()
        };
        assert!(unsupported(&tunnelled, &[]).is_some());
        let keyed = Host { key_secret: Some("k".into()), ..plain.clone() };
        assert!(unsupported(&keyed, &[]).is_some());
        let hop = Host { key_secret: Some("g".into()), ..plain.clone() };
        assert!(unsupported(&plain, &[hop]).is_some());
    }

    #[test]
    fn this_machine_has_an_ssh_it_can_find() {
        assert!(!available("/nonexistent/ssh"));
        if cfg!(unix) {
            assert!(available("/bin/sh"));
        }
    }
}
