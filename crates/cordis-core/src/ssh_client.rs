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
//! Both are [`cordis_local`], which still links no SSH symbol.

use std::path::{Path, PathBuf};
use std::time::Duration;

use cordis_local::{Command, Shell, WindowSize};
use cordis_terminal::{Options, ScreenSize};

use crate::connection::{Connection, ConnectionError};
use crate::dial::{KEEPALIVE_INTERVAL, KEEPALIVE_MISSES};
use crate::session::TerminalSession;

/// How long `ssh -O check` is given to answer.
///
/// A live master answers immediately. A hanging DNS lookup is not a master,
/// and waiting for one would freeze the connect path on a name that russh
/// could have dialled.
const CHECK_BUDGET: Duration = Duration::from_secs(2);

/// How long a master that holds its socket but did not answer in
/// [`CHECK_BUDGET`] is given before it is replaced: one busy elsewhere
/// answers late, and replacing it costs a login.
const PATIENT_CHECK_BUDGET: Duration = Duration::from_secs(5);

/// How long a master that says it is running is given to carry a request
/// to the far side and back. A link that died quietly — a laptop asleep,
/// a network changed — answers nothing until the master's keepalive gives
/// up on it, minutes later.
pub(crate) const ROUND_TRIP_BUDGET: Duration = Duration::from_secs(5);

/// The far side's loopback port a round trip asks for. Nothing listens
/// there, so a server that is there refuses at once — and a server that
/// allows no forwarding refuses too, which is just as much an answer.
pub(crate) const UNANSWERED_PORT: u16 = 1;

/// The proxy a command through the master is given, so that a master that
/// is not there is a failure rather than a fresh login.
const NO_FRESH_LOGIN: &str = "false";

/// An OpenSSH client aimed at one config alias.
///
/// The alias is the stanza name (`Arrhenius`), not the resolved hostname,
/// because that is the name `ssh` takes and the name a ControlPath was keyed
/// on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshClient {
    program: String,
    target: String,
    /// Options before the target (`-p 2222`, `-o ControlPath=…`), for a
    /// host the configuration does not name. Every invocation carries
    /// them, so the check, the master and each session agree on a socket.
    args: Vec<String>,
    /// What the shell was given, offered again to every command on the
    /// lease. Not part of which lease this is.
    environment: Vec<(String, String)>,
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
        Self {
            program: Self::system_program(),
            target: target.into(),
            args: Vec::new(),
            environment: Vec::new(),
        }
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

    /// A ControlMaster answering on the target's socket, for every session
    /// after — Cordis's or a terminal's — to share: the one there, or one
    /// this logs in for.
    ///
    /// One route starts one master at a time; a caller that waited finds
    /// the master the first one left. What the socket path was left holding
    /// is cleared first, as OpenSSH clears it for a client that may become
    /// master: a socket nobody listens on, or a master that never answers.
    /// Unlinking a path closes nothing, so that master's sessions go on.
    ///
    /// A master whose link no longer reaches the far side still answers
    /// `-O check`, and would hold every session given to it with no output
    /// until its keepalive gave up. It is told to stop listening — what it
    /// already carries goes on, as long as its link does — and another
    /// logs in in its place.
    pub async fn ensure_master(
        &self,
        environment: &[(String, String)],
        idle: Duration,
    ) -> Result<(), ConnectionError> {
        let turn = crate::ssh_master::route_lock(self.lease_id());
        let _turn = turn.lock().await;
        if let Some(master) = self.check_within(CHECK_BUDGET).await {
            if usable(master) && self.answers().await {
                return Ok(());
            }
            self.stop_listening().await;
        }
        let config = self.ssh_g().await.ok_or_else(|| {
            ConnectionError::new(format!(
                "ssh could not read the configuration for {}",
                self.target
            ))
        })?;
        let Some(socket) = config.control_path.clone() else {
            return Err(ConnectionError::new(format!(
                "the configuration for {} sets no ControlPath",
                self.target
            )));
        };
        if self.clear(Path::new(&socket)).await? {
            return Ok(());
        }
        self.start_master(&config, environment, idle).await
    }

    /// Makes room at `socket` for a master. `true` when a master there
    /// answered after all, and none is needed.
    async fn clear(&self, socket: &Path) -> Result<bool, ConnectionError> {
        use crate::ssh_master::Socket;
        match crate::ssh_master::socket_at(socket).await {
            Socket::Absent => return Ok(false),
            Socket::Stale => {}
            Socket::Listening => {
                // A master busy elsewhere answers late. One this process
                // may not use stays out: its socket goes, its sessions on.
                if self.check_within(PATIENT_CHECK_BUDGET).await.is_some_and(usable) {
                    return Ok(true);
                }
            }
            Socket::Other => {
                return Err(ConnectionError::new(format!(
                    "{} is in the way of the shared connection",
                    socket.display()
                )));
            }
        }
        match std::fs::remove_file(socket) {
            Ok(()) => Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(ConnectionError::new(format!("{}: {error}", socket.display()))),
        }
    }

    /// `ssh -M -N -f`: authenticated, the master forks into the background
    /// and this returns. Every question the login has goes to `SSH_ASKPASS`
    /// through `environment`; there is no terminal to ask on. A
    /// configuration that keeps no master after its last session gets
    /// `idle`, so a master started here does not outlive its use by long,
    /// and one that probes no link gets the built-in client's keepalive.
    async fn start_master(
        &self,
        config: &SshG,
        environment: &[(String, String)],
        idle: Duration,
    ) -> Result<(), ConnectionError> {
        let log = master_log();
        let mut command = Command::new(&self.program)
            .arg("-M")
            .arg("-N")
            .arg("-f")
            .arg("-o")
            .arg("LogLevel=ERROR")
            .arg("-E")
            .arg(log.to_string_lossy().into_owned());
        for option in config.master_options(idle) {
            command = command.arg(option);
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
        if status == Some(0) {
            if self.check_within(CHECK_BUDGET).await.is_some() {
                return Ok(());
            }
            // Logged in without a socket — the path was taken after all:
            // the login it forked would hold the host open for nothing.
            crate::ssh_master::reap(&log).await;
        }
        Err(ConnectionError::new(master_failure(&said, status)))
    }

    /// Whether a master answers on this target's configured control
    /// socket at all: whether a session's link is still there.
    pub async fn master_running(&self) -> bool {
        self.master().await.is_some()
    }

    /// A master on this target's socket that this process can use: one
    /// that answers, and that it may signal ([`usable`]). Whether to open a
    /// session on it rather than [`Self::ensure_master`], which replaces
    /// one that is not.
    pub async fn master_usable(&self) -> bool {
        self.master().await.is_some_and(usable)
    }

    async fn master(&self) -> Option<Option<u32>> {
        if cfg!(target_os = "ios") || self.target.is_empty() {
            return None;
        }
        self.check_within(CHECK_BUDGET).await
    }

    pub async fn connect(
        self,
        term: impl Into<String>,
        size: ScreenSize,
        options: Options,
    ) -> Result<TerminalSession, ConnectionError> {
        self.connect_recorded(term, &[], size, options, None, None).await
    }

    pub async fn connect_recorded(
        mut self,
        term: impl Into<String>,
        environment: &[(String, String)],
        size: ScreenSize,
        options: Options,
        history: Option<crate::history::HistoryArchive>,
        program: Option<&str>,
    ) -> Result<TerminalSession, ConnectionError> {
        self.environment = environment.to_vec();
        let mut command =
            self.options(true).term(term).relaying_terminal().arg("--").arg(&self.target);
        // What `ssh -t host command` runs in the shell's place.
        if let Some(program) = program {
            command = command.arg(program);
        }
        let shell = Shell::open(command, WindowSize::new(size.columns, size.rows))
            .map_err(ConnectionError::new)?;
        Ok(TerminalSession::start_with(
            shell,
            size,
            options,
            Some(Connection::OpenSsh(self)),
            None,
            None,
            history,
        ))
    }

    /// `ssh -T <alias> <command>`, offering what the shell was given.
    pub(crate) fn exec(&self, command: &str) -> Command {
        self.options(false).arg("--").arg(&self.target).arg(command)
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
            .arg("LogLevel=ERROR")
            // Everything here rides the master. When the master is gone or
            // refuses another session, `ssh` would log in afresh instead: a
            // second-factor host fails that login, after a hang when the
            // server is slow, and leaves a failed login in its log. A proxy
            // that exits at once — and, coming first, overrides the
            // configuration's ProxyJump or ProxyCommand — ends it here.
            .arg("-o")
            .arg(format!("ProxyCommand={NO_FRESH_LOGIN}"));
        for arg in &self.args {
            command = command.arg(arg);
        }
        for (name, value) in &self.environment {
            // `SendEnv` adds to what the configuration sends; `SetEnv` here
            // would replace what it sets. A server that accepts neither
            // starts the same program.
            command = command.env(name, value).arg("-o").arg(format!("SendEnv={name}"));
        }
        command
    }

    /// What a command through the master that `ssh` itself ended (255)
    /// failed on, when it was the master and not the command: what `ssh`
    /// printed is about sockets and proxies, which nobody running tmux
    /// asked about.
    pub(crate) fn shared_failure(&self, status: Option<i32>, stderr: &[u8]) -> Option<String> {
        if status != Some(255) {
            return None;
        }
        let said = String::from_utf8_lossy(stderr);
        if said.contains("Session open refused") {
            return Some(format!(
                "{} refused another session on the shared connection",
                self.target
            ));
        }
        let ours = said.trim().is_empty() || said.contains("Connection closed by UNKNOWN");
        ours.then(|| format!("the shared connection to {} is gone", self.target))
    }

    /// `-O check` within `budget`: `None` when no master answers; else the
    /// pid it reports, when it reports one.
    async fn check_within(&self, budget: Duration) -> Option<Option<u32>> {
        match tokio::time::timeout(budget, self.control("check").capture(1024)).await {
            Ok(Ok(captured)) if captured.succeeded() => {
                Some(reported_pid(&String::from_utf8_lossy(&captured.stderr)))
            }
            _ => None,
        }
    }

    /// Whether the master's link carries a request to the far side and
    /// back. `-O check` is answered by the master alone, which goes on
    /// saying it is running on a link that died quietly; a refused
    /// forward has to come from the server. Any end in time is an answer:
    /// only a link that carries nothing leaves it waiting.
    pub(crate) async fn answers(&self) -> bool {
        let probe = self.forward_stdio(UNANSWERED_PORT);
        tokio::time::timeout(ROUND_TRIP_BUDGET, probe.capture(1024)).await.is_ok()
    }

    /// `ssh -O stop`: the master lets go of its socket and takes no more
    /// sessions, and those it has go on. When it does not answer either,
    /// clearing the socket deals with it.
    async fn stop_listening(&self) {
        let _ = tokio::time::timeout(CHECK_BUDGET, self.control("stop").capture(1024)).await;
    }

    /// `ssh -O exit`: the master ends, and every session on it with it.
    pub(crate) async fn end_master(&self) {
        let _ = tokio::time::timeout(CHECK_BUDGET, self.control("exit").capture(1024)).await;
    }

    /// `ssh -O <operation>`, a request to the master on this client's socket.
    fn control(&self, operation: &str) -> Command {
        let mut command =
            Command::new(&self.program).arg("-O").arg(operation).arg("-o").arg("ConnectTimeout=2");
        for arg in &self.args {
            command = command.arg(arg);
        }
        command.arg("--").arg(&self.target)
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

/// Whether this process can use the master that reported `pid`. One an
/// earlier launch of a sandboxed app left is one this launch may not
/// signal — nor may the `ssh` it starts, which tells its master of a
/// resize by `SIGWINCH`, so its sessions would keep the size they opened
/// with. A master that names no pid is taken at its word.
fn usable(pid: Option<u32>) -> bool {
    pid.is_none_or(cordis_local::may_signal)
}

/// The pid in `-O check`'s `Master running (pid=659)`.
fn reported_pid(said: &str) -> Option<u32> {
    let rest = said.split("(pid=").nth(1)?;
    rest.split(')').next()?.trim().parse().ok()
}

struct SshG {
    host: String,
    port: u16,
    user: String,
    control_path: Option<String>,
    control_persist: bool,
    /// Whether the configuration probes the link (`ServerAliveInterval`).
    keepalive: bool,
}

impl SshG {
    /// What a master started here is told beside its configuration.
    ///
    /// A session through the master offers the variables its own
    /// `SendEnv` names, and the master passes on only those its own
    /// `SendEnv` names too: without `*` here, a session's `TERM_PROGRAM`
    /// never reaches the far side. The master runs no session of its own
    /// (`-N`), so it sends nothing itself.
    fn master_options(&self, idle: Duration) -> Vec<String> {
        let mut settings = vec!["SendEnv=*".to_owned()];
        if !self.control_persist {
            settings.push(format!("ControlPersist={}s", idle.as_secs().max(1)));
        }
        if !self.keepalive {
            settings.push(format!("ServerAliveInterval={}", KEEPALIVE_INTERVAL.as_secs()));
            settings.push(format!("ServerAliveCountMax={KEEPALIVE_MISSES}"));
        }
        settings.into_iter().flat_map(|setting| ["-o".to_owned(), setting]).collect()
    }

    fn parse(text: &str) -> Option<Self> {
        let mut host = None;
        let mut port = None;
        let mut user = None;
        let mut control_path = None;
        let mut control_persist = false;
        let mut keepalive = false;
        for line in text.lines() {
            let Some((key, value)) = line.split_once(' ') else { continue };
            match key {
                "hostname" => host = Some(value.to_owned()),
                "port" => port = value.parse().ok(),
                "user" => user = Some(value.to_owned()),
                "controlpath" if value != "none" => control_path = Some(value.to_owned()),
                "controlpersist" => control_persist = !matches!(value, "no" | "0" | "false"),
                "serveraliveinterval" => keepalive = value != "0",
                _ => {}
            }
        }
        Some(Self {
            host: host?,
            port: port?,
            user: user?,
            control_path,
            control_persist,
            keepalive,
        })
    }
}

/// A file for the master's log, unique to this process and this call.
fn master_log() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let call = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("cordis-ssh-{}-{call}.log", std::process::id()))
}

/// What a failed `ssh -M` said, its last lines; its exit status when it
/// said nothing.
fn master_failure(said: &str, status: Option<i32>) -> String {
    if status == Some(0) {
        // What `ssh` said then is about its socket, not about the host.
        return "ssh logged in, but no master answered on its socket".to_owned();
    }
    let lines: Vec<&str> = said.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() {
        return match status {
            Some(code) => format!("ssh exited with status {code}"),
            None => "ssh was stopped".to_owned(),
        };
    }
    lines[lines.len().saturating_sub(3)..].join("\n")
}

impl SshClient {
    /// The `ssh` a client runs unless told otherwise, by path when the
    /// platform has one.
    pub fn system_program() -> String {
        // The application sets this to the ssh.exe a person chose. The same
        // binary has to do the master check and the attach: a socket one
        // OpenSSH created is not readable by another.
        if let Some(path) = chosen_ssh() {
            return path;
        }
        if cfg!(target_os = "macos") && std::path::Path::new("/usr/bin/ssh").exists() {
            return "/usr/bin/ssh".to_owned();
        }
        "ssh".to_owned()
    }
}

/// `CORDIS_SSH`, when it names a program. Blank is the platform default.
fn chosen_ssh() -> Option<String> {
    chosen_ssh_from(&std::env::var("CORDIS_SSH").unwrap_or_default())
}

fn chosen_ssh_from(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() { None } else { Some(trimmed.to_owned()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_master_s_pid_is_read_from_its_check() {
        assert_eq!(reported_pid("Master running (pid=659)\r\n"), Some(659));
        assert_eq!(reported_pid("Control socket connect(/x): No such file"), None);
        assert_eq!(reported_pid("Master running (pid=)"), None);
    }

    /// This process's own master, or one that names no pid, is used.
    #[test]
    fn a_master_this_process_may_signal_is_usable() {
        assert!(usable(Some(std::process::id())));
        assert!(usable(None));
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

    /// A master whose link died quietly still says it is there, and holds
    /// every shell and command given to it.
    #[test]
    fn a_master_notices_a_dead_link() {
        let target = "user ada\nhostname lab\nport 22\ncontrolpersist no\n";
        let options = |tuning: &str| {
            SshG::parse(&format!("{target}{tuning}")).unwrap().master_options(Duration::ZERO)
        };
        let silent = options("serveraliveinterval 0\nserveralivecountmax 3\n");
        assert!(silent.contains(&"ServerAliveInterval=15".to_owned()), "{silent:?}");
        assert!(silent.contains(&"ServerAliveCountMax=2".to_owned()), "{silent:?}");
        // A configuration that says how often is not overruled.
        let chosen = options("serveraliveinterval 5\nserveralivecountmax 9\n");
        assert!(!chosen.iter().any(|it| it.starts_with("ServerAlive")), "{chosen:?}");
    }

    #[test]
    fn a_master_outlives_its_last_session_only_as_long_as_it_is_told() {
        let target = "user ada\nhostname lab\nport 22\nserveraliveinterval 5\n";
        let options = |persist: &str, idle| {
            SshG::parse(&format!("{target}controlpersist {persist}\n"))
                .unwrap()
                .master_options(Duration::from_secs(idle))
        };
        assert_eq!(options("no", 600), ["-o", "SendEnv=*", "-o", "ControlPersist=600s"]);
        assert_eq!(options("no", 0), ["-o", "SendEnv=*", "-o", "ControlPersist=1s"]);
        assert_eq!(options("28800", 600), ["-o", "SendEnv=*"]);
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

    /// A command through the master never logs in on its own, and when the
    /// master is why it failed, that is what it says.
    #[test]
    fn a_second_command_rides_the_master_or_fails() {
        let client = SshClient::new("lab").args(["-o", "ProxyCommand=none"]);
        let line = format!("{:?}", client.exec("tmux ls"));
        let ours = line.find("\"ProxyCommand=false\"").expect(&line);
        let theirs = line.find("\"ProxyCommand=none\"").expect(&line);
        assert!(ours < theirs, "the first ProxyCommand wins: {line}");

        let refused = b"mux_client_request_session: session request failed: \
                        Session open refused by peer\nConnection closed by UNKNOWN port 65535\n";
        assert_eq!(
            client.shared_failure(Some(255), refused).as_deref(),
            Some("lab refused another session on the shared connection")
        );
        assert_eq!(
            client.shared_failure(Some(255), b"").as_deref(),
            Some("the shared connection to lab is gone")
        );
        assert_eq!(client.shared_failure(Some(255), b"tmux: no server\n"), None);
        assert_eq!(client.shared_failure(Some(1), b""), None);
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

    /// What the consumer asks of the far side's shell is offered beside what
    /// the configuration already sends.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_shell_carries_its_environment() {
        use std::os::unix::fs::PermissionsExt;
        let fake = std::env::temp_dir().join(format!("cordis-fake-ssh-{}", std::process::id()));
        std::fs::write(&fake, "#!/bin/sh\necho \"$TERM_PROGRAM: $*\"\nsleep 5\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let session = SshClient::new("lab")
            .program(fake.to_string_lossy())
            .connect_recorded(
                "xterm-256color",
                &[("TERM_PROGRAM".into(), "probe".into())],
                ScreenSize::new(160, 4),
                Options::default(),
                None,
                Some("top"),
            )
            .await
            .unwrap();
        let seen = tokio::time::timeout(Duration::from_secs(5), async {
            while !session.screen().text().contains("lab") {
                session.changed().await;
            }
        })
        .await;
        let text = session.screen().text();
        std::fs::remove_file(&fake).unwrap();
        session.close().await.unwrap();
        seen.unwrap_or_else(|_| panic!("ssh ran with {text:?}"));
        assert!(text.contains("probe: -tt"), "{text}");
        assert!(text.contains("-o SendEnv=TERM_PROGRAM -- lab top"), "{text}");
    }

    /// A command on the lease offers what the shell was given, the same
    /// way, so a far-side `tmux list-sessions` reads in the shell's locale.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_leased_command_carries_the_shells_environment() {
        use std::os::unix::fs::PermissionsExt;
        let fake =
            std::env::temp_dir().join(format!("cordis-fake-ssh-lease-{}", std::process::id()));
        let script = "#!/bin/sh\necho \"$LANG: $*\"\n[ \"$1\" = -tt ] && sleep 5\nexit 0\n";
        std::fs::write(&fake, script).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let session = SshClient::new("lab")
            .program(fake.to_string_lossy())
            .connect_recorded(
                "xterm-256color",
                &[("LANG".into(), "zh_CN.UTF-8".into())],
                ScreenSize::new(160, 4),
                Options::default(),
                None,
                None,
            )
            .await
            .unwrap();
        let lease = session.connection().expect("a lease");
        let answer = lease.execute("tmux ls").await;
        std::fs::remove_file(&fake).unwrap();
        session.close().await.unwrap();
        let text = answer.expect("the fake answers").text();
        assert!(text.starts_with("zh_CN.UTF-8: -T"), "{text}");
        assert!(text.contains("-o SendEnv=LANG -- lab tmux ls"), "{text}");
    }

    /// Against a real host a key logs in to: `CORDIS_LIVE_SSH=<alias>
    /// cargo test -p cordis-core live_master -- --ignored`. Its socket is
    /// its own, and the master is told to exit after.
    #[tokio::test]
    #[ignore = "needs a host this machine logs in to with a key"]
    async fn live_master_is_started_and_attached_to() {
        let Ok(target) = std::env::var("CORDIS_LIVE_SSH") else { return };
        let client = SshClient::new(target.clone()).args([
            "-o",
            "ControlPath=~/.ssh/cordis-live-%C",
            "-o",
            "BatchMode=yes",
        ]);
        assert!(!client.master_running().await, "a live master was already there");
        client.ensure_master(&[], Duration::from_secs(30)).await.expect("ssh -M");
        assert!(client.master_running().await);
        let echoed = client.exec("echo shared").capture(1024).await.expect("ssh through it");
        assert_eq!(String::from_utf8_lossy(&echoed.stdout).trim(), "shared");
        assert!(client.answers().await, "a live link answers a round trip");
        let _ = client.control("exit").capture(1024).await;
    }
}
