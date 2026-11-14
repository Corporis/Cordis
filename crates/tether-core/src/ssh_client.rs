//! Attaching to an OpenSSH client, usually a ControlMaster.
//!
//! ControlMaster is not an SSH protocol feature. It is OpenSSH's own
//! multiplexing on a Unix socket, and the client that created the socket is
//! the one that knows how to ask it for another session. russh has never
//! heard of it; speaking the mux protocol ourselves would be rewriting the
//! client that already owns it.
//!
//! So this is `ssh`, as a producer. The interactive shell is a
//! pseudo-terminal running `ssh -tt`. A second command is `ssh -T` on pipes.
//! Both are [`tether_local`], which still links no SSH symbol.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sha1::{Digest, Sha1};
use tether_local::{Command, Shell, WindowSize};
use tether_terminal::{Options, ScreenSize};

use crate::connection::{Connection, ConnectionError};
use crate::session::TerminalSession;

/// How long `ssh -O check` is given to answer.
///
/// A live master answers immediately. A hanging DNS lookup is not a master,
/// and waiting for one would freeze the connect path on a name that russh
/// could have dialled.
const CHECK_BUDGET: Duration = Duration::from_secs(2);

/// An OpenSSH client aimed at one config alias.
///
/// The alias is the stanza name (`Arrhenius`), not the resolved hostname,
/// because that is the name `ssh` takes and the name a ControlPath was keyed
/// on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshClient {
    program: String,
    target: String,
    /// Set when the default ControlPath missed a live master — usually
    /// because `%C` was hashed with a different local hostname than today.
    control_path: Option<String>,
    /// Options before the target (`-p 2222`, `-o ControlPath=…`), for a
    /// host the configuration does not name. Every invocation carries
    /// them, so the check, the master and each session agree on a socket.
    args: Vec<String>,
}

/// What `ssh -G` resolves a target to: where it goes, and how it shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenSshConfig {
    pub hostname: String,
    pub user: String,
    pub port: u16,
    /// `None` when the configuration multiplexes nothing.
    pub control_path: Option<String>,
    /// Whether a master outlives its first session (`ControlPersist`).
    pub control_persist: bool,
}

impl SshClient {
    pub fn new(target: impl Into<String>) -> Self {
        Self { program: default_ssh(), target: target.into(), control_path: None, args: Vec::new() }
    }

    /// Which binary to exec. Tests inject a fake; production leaves the default.
    pub fn program(mut self, program: impl Into<String>) -> Self {
        self.program = program.into();
        self
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    /// Options placed before the target on every invocation.
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// The program that answers, for a person told which one did.
    pub fn program_path(&self) -> &str {
        &self.program
    }

    /// What `ssh -G` makes of the target, or `None` when it cannot say.
    pub async fn resolve(&self) -> Option<OpenSshConfig> {
        let config = self.ssh_g().await?;
        Some(OpenSshConfig {
            hostname: config.host,
            user: config.user,
            port: config.port,
            control_path: config.control_path,
            control_persist: config.control_persist,
        })
    }

    /// Logs in with `ssh` and leaves a ControlMaster behind it, for every
    /// session after — Tether's or a terminal's — to share.
    ///
    /// `ssh -M -N -f`: authenticated, the master forks into the background
    /// and this returns. Every question the login has goes to `SSH_ASKPASS`
    /// through `environment`; there is no terminal to ask on. A
    /// configuration that keeps no master after its last session gets
    /// `idle`, so a master started here does not outlive its use by long.
    pub async fn start_master(
        &self,
        environment: &[(String, String)],
        idle: Duration,
    ) -> Result<(), ConnectionError> {
        let config = self.ssh_g().await.ok_or_else(|| {
            ConnectionError::new(format!(
                "ssh could not read the configuration for {}",
                self.target
            ))
        })?;
        if config.control_path.is_none() && self.control_path.is_none() {
            return Err(ConnectionError::new(format!(
                "the configuration for {} sets no ControlPath",
                self.target
            )));
        }
        let log = master_log();
        let mut command = Command::new(&self.program)
            .arg("-M")
            .arg("-N")
            .arg("-f")
            .arg("-o")
            .arg("LogLevel=ERROR")
            .arg("-E")
            .arg(log.to_string_lossy().into_owned());
        if let Some(path) = &self.control_path {
            command = command.arg("-o").arg(format!("ControlPath={path}"));
        }
        if !config.control_persist {
            command = command.arg("-o").arg(format!("ControlPersist={}s", idle.as_secs().max(1)));
        }
        for arg in &self.args {
            command = command.arg(arg);
        }
        for (key, value) in environment {
            command = command.env(key, value);
        }
        let status = command.arg("--").arg(&self.target).status().await;
        // The daemon keeps the file open; it is unlinked, not left behind.
        let said = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(&log);
        let status = status.map_err(ConnectionError::new)?;
        if status == Some(0) && self.check(None).await {
            return Ok(());
        }
        Err(ConnectionError::new(master_failure(&said, status)))
    }

    /// Whether a multiplexing master will accept another session.
    ///
    /// Tries `ssh -O check` first, which is what a person at a prompt would
    /// get. If that misses because `%C` was hashed under another local
    /// hostname, looks for a sibling socket OpenSSH would have used then.
    pub async fn master_running(&self) -> bool {
        if cfg!(target_os = "ios") || self.target.is_empty() {
            return false;
        }
        if self.check(None).await {
            return true;
        }
        self.discover_alternate_socket().await.is_some()
    }

    /// An interactive shell on the far side of this client.
    ///
    /// `-tt` forces a remote pseudo-terminal even if ssh is unsure it has a
    /// local one. `BatchMode` is load-bearing: a master that died between
    /// the check and this call must fail rather than prompt inside the
    /// terminal for a password the person was not asked to give this process.
    /// Picks an explicit ControlPath when the default `%C` missed a live master.
    pub(crate) async fn with_resolved_path(mut self) -> Self {
        if self.control_path.is_none() && !self.check(None).await {
            self.control_path = self.discover_alternate_socket().await;
        }
        self
    }

    pub async fn connect(
        self,
        term: impl Into<String>,
        size: ScreenSize,
        options: Options,
    ) -> Result<TerminalSession, ConnectionError> {
        self.connect_recorded(term, size, options, None).await
    }

    pub async fn connect_recorded(
        self,
        term: impl Into<String>,
        size: ScreenSize,
        options: Options,
        history: Option<crate::history::HistoryArchive>,
    ) -> Result<TerminalSession, ConnectionError> {
        let this = self.with_resolved_path().await;
        let term = term.into();
        let command = this.ssh_command(true).term(term);
        let shell = Shell::open(command, WindowSize::new(size.columns, size.rows))
            .map_err(ConnectionError::new)?;
        Ok(TerminalSession::start_with(
            shell,
            size,
            options,
            Connection::OpenSsh(this),
            None,
            None,
            history,
        ))
    }

    pub(crate) fn exec(&self, command: &str) -> Command {
        self.ssh_command(false).arg(command)
    }

    /// `ssh -s <alias> <name>`: a subsystem on the far side, which its
    /// `sshd` resolves to a program without a shell parsing anything.
    pub(crate) fn subsystem(&self, name: &str) -> Command {
        self.options(false).arg("-s").arg("--").arg(&self.target).arg(name)
    }

    /// `ssh -W host:port`: one TCP connection to the far side's loopback,
    /// carried on this process's standard streams. A ControlMaster serves
    /// it without another authentication, the same way `ssh -s` is served.
    pub(crate) fn forward_stdio(&self, port: u16) -> Command {
        self.options(false).arg("-W").arg(format!("127.0.0.1:{port}")).arg("--").arg(&self.target)
    }

    /// Same target, same master: cloned clients are one lease.
    pub(crate) fn lease_id(&self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        self.target.hash(&mut hasher);
        self.args.hash(&mut hasher);
        hasher.finish()
    }

    fn ssh_command(&self, tty: bool) -> Command {
        self.options(tty).arg("--").arg(&self.target)
    }

    /// Everything before the target: how to reach it, not what to run there.
    fn options(&self, tty: bool) -> Command {
        let mut command = Command::new(&self.program)
            .arg(if tty { "-tt" } else { "-T" })
            .arg("-o")
            .arg("BatchMode=yes")
            // Diagnostics on stdout/stderr would be parsed as tmux metadata
            // or, on an attach stream, as a protocol failure. The mux already
            // authenticated; a warning is not an answer.
            .arg("-o")
            .arg("LogLevel=ERROR");
        if let Some(path) = &self.control_path {
            command = command.arg("-o").arg(format!("ControlPath={path}"));
        }
        for arg in &self.args {
            command = command.arg(arg);
        }
        command
    }

    async fn check(&self, control_path: Option<&str>) -> bool {
        let mut command =
            Command::new(&self.program).arg("-O").arg("check").arg("-o").arg("ConnectTimeout=2");
        if let Some(path) = control_path.or(self.control_path.as_deref()) {
            command = command.arg("-o").arg(format!("ControlPath={path}"));
        }
        for arg in &self.args {
            command = command.arg(arg);
        }
        command = command.arg("--").arg(&self.target);
        match tokio::time::timeout(CHECK_BUDGET, command.capture(1024)).await {
            Ok(Ok(captured)) => captured.succeeded(),
            _ => false,
        }
    }

    /// A ControlPath hashed with a local hostname this machine no longer
    /// uses. `%C` is SHA1 of `%l%h%p%r`; a laptop that picked up a new
    /// FQDN looks for a different socket than the master that is still
    /// running from this morning.
    async fn discover_alternate_socket(&self) -> Option<String> {
        let config = self.ssh_g().await?;
        let current = PathBuf::from(config.control_path.as_deref()?);
        let dir = current.parent()?;
        let name = current.file_name().and_then(|n| n.to_str())?;

        for local in local_host_names() {
            let hashed = percent_c(&local, &config.host, config.port, &config.user);
            let Some(candidate_name) = replace_hash(name, &hashed) else {
                continue;
            };
            let candidate = dir.join(candidate_name);
            if candidate == current {
                continue;
            }
            if !is_socket(&candidate) {
                continue;
            }
            let path = candidate.to_string_lossy().into_owned();
            if self.check(Some(&path)).await {
                return Some(path);
            }
        }
        self.scan_control_dir(&current, name).await
    }

    /// Every live socket next to the expected ControlPath. Hostname hashing
    /// misses names this process cannot see (`scutil` absent from a GUI
    /// PATH); `ssh -O check` on the socket itself is the authority.
    async fn scan_control_dir(&self, current: &Path, name: &str) -> Option<String> {
        let dir = current.parent()?;
        let prefix = control_prefix(name);
        let entries = std::fs::read_dir(dir).ok()?;
        let mut tried = 0;
        for entry in entries {
            if tried >= 16 {
                break;
            }
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            if path == *current {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !file_name.starts_with(prefix) {
                continue;
            }
            if !is_socket(&path) {
                continue;
            }
            tried += 1;
            let path = path.to_string_lossy().into_owned();
            if self.check(Some(&path)).await {
                return Some(path);
            }
        }
        None
    }

    async fn ssh_g(&self) -> Option<SshG> {
        let mut command = Command::new(&self.program).arg("-G");
        for arg in &self.args {
            command = command.arg(arg);
        }
        let command = command.arg("--").arg(&self.target);
        let captured =
            tokio::time::timeout(CHECK_BUDGET, command.capture(8 * 1024)).await.ok()?.ok()?;
        SshG::parse(&String::from_utf8_lossy(&captured.stdout))
    }
}

struct SshG {
    host: String,
    port: u16,
    user: String,
    control_path: Option<String>,
    control_persist: bool,
}

impl SshG {
    fn parse(text: &str) -> Option<Self> {
        let mut host = None;
        let mut port = None;
        let mut user = None;
        let mut control_path = None;
        let mut control_persist = false;
        for line in text.lines() {
            let Some((key, value)) = line.split_once(' ') else { continue };
            match key {
                "hostname" => host = Some(value.to_owned()),
                "port" => port = value.parse().ok(),
                "user" => user = Some(value.to_owned()),
                "controlpath" if value != "none" => control_path = Some(value.to_owned()),
                "controlpersist" => control_persist = !matches!(value, "no" | "0" | "false"),
                _ => {}
            }
        }
        Some(Self { host: host?, port: port?, user: user?, control_path, control_persist })
    }
}

/// SHA1 of `%l%h%p%r`, which is OpenSSH's `%C`.
fn percent_c(local: &str, host: &str, port: u16, user: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(local.as_bytes());
    hasher.update(host.as_bytes());
    hasher.update(port.to_string().as_bytes());
    hasher.update(user.as_bytes());
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Replaces a 40-character hex run in the filename with another `%C`.
///
/// ControlPath is `~/.ssh/cm-%C` for the people this exists for. Anything
/// without a hash in it is not a `%C` path, and guessing would attach to
/// the wrong master.
fn replace_hash(name: &str, hashed: &str) -> Option<String> {
    let bytes = name.as_bytes();
    if bytes.len() < 40 {
        return None;
    }
    let start =
        (0..=bytes.len() - 40).find(|&i| bytes[i..i + 40].iter().all(|b| b.is_ascii_hexdigit()))?;
    let mut replaced = name.to_owned();
    replaced.replace_range(start..start + 40, hashed);
    Some(replaced)
}

/// The filename up to a `%C` hash, e.g. `cm-` from `cm-<40 hex>`.
fn control_prefix(name: &str) -> &str {
    let bytes = name.as_bytes();
    if bytes.len() < 40 {
        return name;
    }
    match (0..=bytes.len() - 40).find(|&i| bytes[i..i + 40].iter().all(|b| b.is_ascii_hexdigit())) {
        Some(0) => "",
        Some(start) => &name[..start],
        None => name,
    }
}

fn is_socket(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        std::fs::metadata(path).map(|m| m.file_type().is_socket()).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// A file for the master's log, unique to this process and this call.
fn master_log() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let call = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("tether-ssh-{}-{call}.log", std::process::id()))
}

/// What a failed `ssh -M` said, its last lines; its exit status when it
/// said nothing.
fn master_failure(said: &str, status: Option<i32>) -> String {
    let lines: Vec<&str> = said.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() {
        return match status {
            Some(0) => "ssh logged in, but no master answered on its socket".to_owned(),
            Some(code) => format!("ssh exited with status {code}"),
            None => "ssh was stopped".to_owned(),
        };
    }
    lines[lines.len().saturating_sub(3)..].join("\n")
}

fn local_host_names() -> Vec<String> {
    let mut names = Vec::new();
    fn push(names: &mut Vec<String>, value: String) {
        let value = value.trim().to_owned();
        if !value.is_empty() && !names.contains(&value) {
            names.push(value);
        }
    }
    fn run(names: &mut Vec<String>, program: &str, args: &[&str]) {
        let mut command = std::process::Command::new(program);
        command.args(args);
        if let Ok(output) = command.output()
            && output.status.success()
        {
            push(names, String::from_utf8_lossy(&output.stdout).into_owned());
        }
    }

    // Absolute paths: a GUI application often has a PATH that does not
    // include `/usr/sbin`, and a missing `scutil` is how `%C` hashed under
    // yesterday's local name is never tried.
    run(&mut names, "/bin/hostname", &[]);
    run(&mut names, "/bin/hostname", &["-s"]);
    run(&mut names, "/bin/hostname", &["-f"]);

    if cfg!(target_os = "macos") {
        for key in ["LocalHostName", "ComputerName", "HostName"] {
            run(&mut names, "/usr/sbin/scutil", &["--get", key]);
        }
    }

    let extras: Vec<String> = names
        .iter()
        .filter_map(|name| name.split('.').next().map(|short| format!("{short}.local")))
        .collect();
    for extra in extras {
        push(&mut names, extra);
    }
    names
}

fn default_ssh() -> String {
    // The application sets this to the ssh.exe a person chose. The same
    // binary has to do the master check and the attach: a socket one OpenSSH
    // created is not readable by another.
    if let Some(path) = chosen_ssh() {
        return path;
    }
    if cfg!(target_os = "macos") && std::path::Path::new("/usr/bin/ssh").exists() {
        return "/usr/bin/ssh".to_owned();
    }
    "ssh".to_owned()
}

/// `TETHER_SSH`, when it names a program. Blank is the platform default.
fn chosen_ssh() -> Option<String> {
    chosen_ssh_from(&std::env::var("TETHER_SSH").unwrap_or_default())
}

fn chosen_ssh_from(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() { None } else { Some(trimmed.to_owned()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_c_matches_openssh() {
        assert_eq!(
            percent_c("RoydeMacBook-Air.local", "login.hpc.arrhenius.naiss.se", 22, "jicli594"),
            "262eb38b5e7150890591c6caa5b44dc96d090b52"
        );
    }

    #[test]
    fn ssh_g_reads_how_a_target_shares() {
        let shared = SshG::parse(
            "user ada\nhostname lab.example.org\nport 22\ncontrolmaster auto\n\
             controlpath /home/ada/.ssh/sockets/ada@lab-22\ncontrolpersist 28800\n",
        )
        .unwrap();
        assert_eq!(shared.control_path.as_deref(), Some("/home/ada/.ssh/sockets/ada@lab-22"));
        assert!(shared.control_persist);
        let alone = SshG::parse("user ada\nhostname lab\nport 2222\ncontrolpersist no\n").unwrap();
        assert_eq!((alone.control_path, alone.control_persist, alone.port), (None, false, 2222));
        let none = SshG::parse("user a\nhostname h\nport 22\ncontrolpath none\n").unwrap();
        assert_eq!(none.control_path, None);
    }

    #[test]
    fn a_failed_master_says_what_ssh_said_last() {
        let said = "\nssh: connect to host lab port 22: Connection refused\n";
        assert_eq!(
            master_failure(said, Some(255)),
            "ssh: connect to host lab port 22: Connection refused"
        );
        assert_eq!(master_failure("", Some(255)), "ssh exited with status 255");
    }

    /// The same options reach every invocation, and two clients that
    /// differ in them are two leases.
    #[test]
    fn options_before_the_target_are_part_of_the_client() {
        let plain = SshClient::new("lab");
        let ported = SshClient::new("lab").args(["-p", "2222"]);
        assert_ne!(plain.lease_id(), ported.lease_id());
        assert_eq!(ported.clone().lease_id(), ported.lease_id());
    }

    /// Against a real host a key logs in to: `TETHER_LIVE_SSH=<alias>
    /// cargo test -p tether-core live_master -- --ignored`. Its socket is
    /// its own, and the master is told to exit after.
    #[tokio::test]
    #[ignore = "needs a host this machine logs in to with a key"]
    async fn live_master_is_started_and_attached_to() {
        let Ok(target) = std::env::var("TETHER_LIVE_SSH") else { return };
        let client = SshClient::new(target.clone()).args([
            "-o",
            "ControlPath=~/.ssh/tether-live-%C",
            "-o",
            "BatchMode=yes",
        ]);
        assert!(!client.master_running().await, "a live master was already there");
        client.start_master(&[], Duration::from_secs(30)).await.expect("ssh -M");
        assert!(client.master_running().await);
        let echoed = client.exec("echo shared").capture(1024).await.expect("ssh through it");
        assert_eq!(String::from_utf8_lossy(&echoed.stdout).trim(), "shared");
        let mut exit = Command::new(&client.program).arg("-O").arg("exit");
        for arg in &client.args {
            exit = exit.arg(arg);
        }
        let _ = exit.arg("--").arg(&target).capture(1024).await;
    }

    #[test]
    fn a_hash_in_the_filename_is_replaced() {
        let name = "cm-0093acfd828fe3b9300414f1e65cfe23aba737bb";
        let hashed = "262eb38b5e7150890591c6caa5b44dc96d090b52";
        assert_eq!(
            replace_hash(name, hashed).as_deref(),
            Some("cm-262eb38b5e7150890591c6caa5b44dc96d090b52")
        );
        assert_eq!(replace_hash("mux-%r@%h:%p", hashed), None);
    }
}
