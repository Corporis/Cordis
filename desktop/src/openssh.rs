//! Which SSH client logs in: the system's OpenSSH, or the built-in one.
//!
//! OpenSSH is preferred where it can share. A login it makes leaves a
//! ControlMaster behind, and every session after — this app's tabs, its
//! file browser and forwarded ports, and an `ssh` typed in any terminal on
//! this machine — rides that
//! one connection. The built-in client (russh) is the fallback: on a
//! machine without `ssh`, on Windows, whose OpenSSH has no ControlMaster,
//! and for a host whose way in only this app knows — a key kept in the
//! keychain, a Cloudflare tunnel.
//!
//! What is decided here is pure: the choice, and the command line that
//! reaches a host. Running `ssh` is the binary's.

use crate::hosts::Host;

/// Where a master this app starts keeps its socket when the configuration
/// names none: `~/.ssh`, which OpenSSH documents for it, and short — a Unix
/// socket path is limited to 104 bytes on a Mac, and `ssh` adds a suffix
/// to it while it binds.
pub const OWN_CONTROL_PATH: &str = "~/.ssh/tether-%C";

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
    /// is chosen and this machine has it. OpenSSH chosen on a machine that
    /// no longer has it is the built-in client, not a login that fails.
    pub fn chosen(saved: Option<Engine>, available: bool) -> Engine {
        match saved {
            Some(Engine::OpenSsh) | None if available => Engine::OpenSsh,
            _ => Engine::BuiltIn,
        }
    }
}

/// The client that logs in now: Settings ▸ Network's choice, or OpenSSH
/// when nothing is chosen and this machine has it.
pub fn current() -> Engine {
    let saved = crate::network::Network::load().ssh;
    Engine::chosen(saved, available(&tether_ffi::openssh_program()))
}

/// Whether this machine has an OpenSSH that can share a connection.
/// `program` is the one the SDK would run (`tether_ffi::openssh_program`).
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
    if host.tunnel.is_some() {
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

/// The host spelled out, for one the configuration does not name. `hops`
/// are its jump hosts as `-J` takes them ([`jump_spec`], or an alias).
pub fn explicit(host: &Host, hops: &[String]) -> Plan {
    let mut args = vec!["-p".to_owned(), host.port.to_string()];
    if !host.username.is_empty() {
        args.extend(["-l".to_owned(), host.username.clone()]);
    }
    if let Some(key) = &host.key_path {
        args.extend(["-i".to_owned(), key.clone()]);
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

/// The options that give a target a socket, for a configuration that
/// gives it none: without one nothing is shared, not even between tabs.
pub fn with_own_socket(plan: Plan) -> Plan {
    let mut args = plan.args;
    args.extend(["-o".to_owned(), format!("ControlPath={OWN_CONTROL_PATH}")]);
    Plan { target: plan.target, args }
}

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
        // Chosen and gone: the built-in client, not a login that fails.
        assert_eq!(Engine::chosen(Some(Engine::OpenSsh), false), Engine::BuiltIn);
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
    fn a_host_the_configuration_does_not_name_is_spelled_out() {
        let mut gpu = host("Lab GPU", "10.0.0.4", 2222, "ada");
        gpu.key_path = Some("~/.ssh/id_lab".into());
        let gate = host("gate", "gate.example.org", 22, "ada");
        let plan = explicit(&gpu, &[jump_spec(&gate)]);
        assert_eq!(plan.target, "10.0.0.4");
        assert_eq!(
            plan.args,
            ["-p", "2222", "-l", "ada", "-i", "~/.ssh/id_lab", "-J", "ada@gate.example.org"]
        );
        assert_eq!(aliased(&gpu, &["gate".into()]).args, ["-J", "gate"]);
        assert_eq!(aliased(&gpu, &[]).target, "Lab GPU");
        assert_eq!(jump_spec(&host("g", "g.example", 2200, "")), "g.example:2200");
        let shared = with_own_socket(plan);
        assert_eq!(shared.args[shared.args.len() - 2..], ["-o", "ControlPath=~/.ssh/tether-%C"]);
    }

    #[test]
    fn a_way_in_only_this_app_knows_stays_with_the_built_in_client() {
        let plain = host("lab", "lab", 22, "ada");
        assert_eq!(unsupported(&plain, &[]), None);
        let tunnelled = Host { tunnel: Some("ssh.example.org".into()), ..plain.clone() };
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
