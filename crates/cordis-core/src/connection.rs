//! Running a second command where a session's shell is already running.
//!
//! A terminal session is one byte stream. Some things a consumer wants —
//! listing what is running, attaching to a multiplexer — are a *second*
//! stream to the same machine, and the interesting part is that the question
//! "how do I start another command over there?" has two answers that look
//! nothing alike: another channel on an authenticated SSH session, or another
//! process on this computer.
//!
//! This is the seam that makes them one answer, for the same reason
//! [`Producer`] is: a feature built on top of it — tmux is the one that
//! exists — is then written once and works on both, instead of being a remote
//! feature with a local special case bolted on afterwards.
//!
//! No protocol is spoken here and none is understood. What crosses is a
//! command line and bytes (spec §8).
//!
//! [`Producer`]: crate::Producer

use std::sync::Arc;
use std::time::Duration;

use cordis_local::{Command, Stream};
use cordis_ssh::{Output, Session, Shell};
use cordis_terminal::{Options, ScreenSize};

use crate::error::CordisError;
use crate::local::Local;
use crate::session::TerminalSession;
use crate::ssh_client::{ROUND_TRIP_BUDGET, SshClient, UNANSWERED_PORT};

/// How much a command run for its answer may produce before it is refused.
const ANSWER_LIMIT: usize = 1024 * 1024;

/// How long such a command is given to answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(15);

/// Why a command could not be run, or stopped being runnable.
///
/// A sentence, not a code, and for the same reason as everywhere else here:
/// which side answered and what number it used are diagnostic context, never
/// the shape a consumer matches on (spec §18).
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
#[error("{cause}")]
pub struct ConnectionError {
    pub cause: String,
}

impl ConnectionError {
    pub(crate) fn new(cause: impl std::fmt::Display) -> Self {
        Self { cause: cause.to_string() }
    }
}

/// Everything a finished command left behind.
///
/// The two streams stay apart. A command whose output is *parsed* puts its
/// answer on one and its reason for failing on the other, and merging them
/// would hand a warning to a parser as data. (A [`Producer`] merges them, for
/// the opposite and equally good reason: a person is reading it.)
///
/// [`Producer`]: crate::Producer
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    /// The exit status, or `None` when a signal ended the program.
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Capture {
    pub fn succeeded(&self) -> bool {
        self.status == Some(0)
    }

    /// What the command answered, as text. Lossy on purpose: a command run
    /// for its answer is a command whose answer is text, and refusing the
    /// whole reply over one bad byte would be a worse failure than a
    /// replacement character.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// Why it failed, in the command's own words, or a sentence of ours when
    /// it did not say.
    pub fn complaint(&self) -> String {
        let said = String::from_utf8_lossy(&self.stderr);
        let said = said.trim();
        if said.is_empty() { "The command failed.".to_owned() } else { said.to_owned() }
    }
}

/// A lease on whatever can run a command where a session's shell is running.
///
/// Cloneable, and cheap to clone, because it is a *lease* rather than a
/// resource: the remote arm shares one authenticated session, and the local
/// arm holds nothing but the variables its shell was given — the right to
/// start a process on this computer was not granted by anybody and cannot be
/// lost.
///
/// A command run on the lease gets the environment its session's shell was
/// given — on this machine set on the process, on the far side asked for as
/// the shell's were (`SendEnv`, `env` requests). The consumer chose those
/// variables; a command beside the shell that read its output in another
/// locale would mangle what the shell shows correctly (a tmux session named
/// 开发 listed as `____`).
#[derive(Clone)]
pub enum Connection {
    /// The authenticated session the shell was opened on. A second command
    /// is a channel, which costs a round trip rather than a handshake.
    Remote(Arc<Session>),
    /// This machine, and what is set on each command started here.
    Local(Arc<[(String, String)]>),
    /// An OpenSSH client, typically attached to a ControlMaster another
    /// process already authenticated. A second command is another `ssh`
    /// invocation, which the master serves without a handshake.
    OpenSsh(SshClient),
}

impl Connection {
    /// The address a remote session's socket reached, when it went straight
    /// there: which machine answered for a name that has several. What a
    /// reconnect dials again (a [`Route`](crate::Route) over TCP to it) to
    /// come back to that machine — its tmux, its files — rather than
    /// whichever one the name points at next.
    pub fn address(&self) -> Option<std::net::IpAddr> {
        match self {
            Self::Remote(session) => session.address(),
            Self::Local(_) | Self::OpenSsh(_) => None,
        }
    }

    /// Whether the link still carries a request to the far side and back,
    /// within a few seconds. A link that died quietly — a laptop asleep, a
    /// network changed — goes on looking open, and holds every session on
    /// it without output, until its keepalive gives up on it: `false` is
    /// that, a request held without a reply. One already closed fails at
    /// once and says so elsewhere. This machine always answers.
    pub async fn answers(&self) -> bool {
        match self {
            // Refused at once by a server that is there, allowed to forward
            // or not; a listener there answers just the same.
            Self::Remote(session) => tokio::time::timeout(
                ROUND_TRIP_BUDGET,
                session.direct_tcpip("127.0.0.1", UNANSWERED_PORT),
            )
            .await
            .is_ok(),
            Self::Local(_) => true,
            Self::OpenSsh(client) => client.answers().await,
        }
    }

    /// Ends the link under every session on it, and each ends as lost:
    /// what is done with one that no longer [`answers`](Self::answers),
    /// rather than waiting for its keepalive. This machine's is not a link.
    pub async fn sever(&self) {
        match self {
            Self::Remote(session) => {
                let _ = tokio::time::timeout(ROUND_TRIP_BUDGET, session.abandon()).await;
            }
            Self::Local(_) => {}
            Self::OpenSsh(client) => client.end_master().await,
        }
    }

    /// Runs `command` without a terminal or another authentication, and
    /// waits for everything it had to say.
    ///
    /// Bounded in size and in time: a command run for its answer has an
    /// expected size and an expected duration, and one that exceeds either
    /// is the wrong command or a program in a loop — waiting it out would
    /// answer a mistake by exhausting memory or a person's patience.
    pub async fn execute(&self, command: &str) -> Result<Capture, CordisError> {
        self.execute_within(command, ANSWER_TIMEOUT).await
    }

    /// [`execute`](Self::execute), waiting up to `timeout`: for a command
    /// a person runs and waits on — a Shortcut's — rather than one asked
    /// for an answer.
    pub async fn execute_within(
        &self,
        command: &str,
        timeout: Duration,
    ) -> Result<Capture, CordisError> {
        tokio::time::timeout(timeout, self.capture(command, ANSWER_LIMIT))
            .await
            .map_err(|_| CordisError::TimedOut { millis: timeout.as_millis() as u64 })?
            .map_err(CordisError::from)
    }

    /// `command`'s output, each stream bounded by `limit`.
    async fn capture(&self, command: &str, limit: usize) -> Result<Capture, ConnectionError> {
        match self {
            Self::Remote(session) => {
                let mut channel = session.exec(command).await.map_err(ConnectionError::new)?;
                let mut capture = Capture { status: None, stdout: Vec::new(), stderr: Vec::new() };

                while let Some(output) = channel.next_output().await {
                    match output {
                        Output::Stdout(bytes) => capture.stdout.extend(bytes),
                        Output::Stderr(bytes) => capture.stderr.extend(bytes),
                        Output::Exited(status) => capture.status = Some(status as i32),
                    }
                    if capture.stdout.len() > limit || capture.stderr.len() > limit {
                        return Err(ConnectionError::new(format!(
                            "the command produced more than {limit} bytes"
                        )));
                    }
                }
                Ok(capture)
            }
            Self::Local(environment) => {
                let captured = shell_command(command, environment)
                    .capture(limit)
                    .await
                    .map_err(ConnectionError::new)?;
                Ok(Capture {
                    status: captured.status,
                    stdout: captured.stdout,
                    stderr: captured.stderr,
                })
            }
            Self::OpenSsh(client) => {
                let captured =
                    client.exec(command).capture(limit).await.map_err(ConnectionError::new)?;
                if let Some(reason) = client.shared_failure(captured.status, &captured.stderr) {
                    return Err(ConnectionError::new(reason));
                }
                Ok(Capture {
                    status: captured.status,
                    stdout: captured.stdout,
                    stderr: captured.stderr,
                })
            }
        }
    }

    /// Starts `command` and keeps its input and output open.
    pub async fn open(&self, command: &str) -> Result<Channel, ConnectionError> {
        match self {
            Self::Remote(session) => session
                .exec(command)
                .await
                .map(|shell| Channel::Remote(Some(shell)))
                .map_err(ConnectionError::new),
            Self::Local(environment) => Stream::start(&shell_command(command, environment))
                .map(|stream| Channel::Local(Box::new(stream)))
                .map_err(ConnectionError::new),
            Self::OpenSsh(client) => Stream::start(&client.exec(command))
                .map(|stream| Channel::Local(Box::new(stream)))
                .map_err(ConnectionError::new),
        }
    }

    /// Opens a channel to the SFTP server where this connection is.
    ///
    /// Not a command line: on a remote session it is the `sftp` subsystem,
    /// so the server runs whichever program its administrator configured and
    /// no shell on the far side parses anything — a login banner printed by
    /// a profile script cannot land in the middle of the protocol. Through
    /// OpenSSH it is `ssh -s`, the same request. On this machine it is the
    /// `sftp-server` OpenSSH installed, started directly, which speaks the
    /// same protocol to the same client: files here and files there are one
    /// implementation, as a second command is.
    pub async fn sftp(&self) -> Result<Channel, ConnectionError> {
        match self {
            Self::Remote(session) => session
                .subsystem("sftp")
                .await
                .map(|shell| Channel::Remote(Some(shell)))
                .map_err(ConnectionError::new),
            Self::Local(_) => {
                let server = local_sftp_server()
                    .ok_or_else(|| ConnectionError::new("no sftp-server on this machine"))?;
                // At home, as `sshd` starts it. Left alone it would start
                // wherever this process is, which for an application the
                // Finder launched is `/` — and `.` would be the whole disk.
                let mut command = Command::new(server.to_string_lossy());
                if let Some(home) = std::env::home_dir() {
                    command = command.directory(home);
                }
                Stream::start(&command)
                    .map(|stream| Channel::Local(Box::new(stream)))
                    .map_err(ConnectionError::new)
            }
            Self::OpenSsh(client) => Stream::start(&client.subsystem("sftp"))
                .map(|stream| Channel::Local(Box::new(stream)))
                .map_err(ConnectionError::new),
        }
    }

    /// Opens an interactive shell where this connection already is.
    ///
    /// Another channel on a remote session, another process on this machine —
    /// the same split as [`Self::open`], with a pseudo-terminal attached. A
    /// second terminal tab is this, not another handshake: the password and
    /// whatever else the server asked were spent getting the lease.
    pub async fn shell(
        &self,
        term: &str,
        size: ScreenSize,
        options: Options,
    ) -> Result<TerminalSession, ConnectionError> {
        self.shell_recorded(term, &[], size, options, None, None).await
    }

    /// [`Self::shell`], asking for `environment`, writing on to `history`,
    /// and running `command` in the shell's place when one is given, as
    /// `ssh -t host command` does.
    pub async fn shell_recorded(
        &self,
        term: &str,
        environment: &[(String, String)],
        size: ScreenSize,
        options: Options,
        history: Option<crate::history::HistoryArchive>,
        command: Option<&str>,
    ) -> Result<TerminalSession, ConnectionError> {
        // A link that died quietly would take the shell and show nothing
        // until its keepalive gave up. Refused here, the consumer logs in
        // afresh, and that login replaces it.
        if !self.answers().await {
            return Err(ConnectionError::new("the connection does not answer"));
        }
        match self {
            Self::Remote(session) => {
                let shell = session
                    .shell(
                        term,
                        environment,
                        cordis_ssh::WindowSize::new(size.columns as u32, size.rows as u32),
                        command,
                    )
                    .await
                    .map_err(ConnectionError::new)?;
                Ok(TerminalSession::start_with(
                    shell,
                    size,
                    options,
                    Some(self.clone()),
                    None,
                    None,
                    history,
                ))
            }
            Self::Local(_) => Local::running(command.map_or_else(
                || with_environment(Command::login_shell(), environment),
                |command| shell_command(command, environment),
            ))
            .term(term)
            .size(size)
            .options(options)
            .history(history)
            .open()
            .await
            .map_err(ConnectionError::new),
            Self::OpenSsh(client) => {
                client
                    .clone()
                    .connect_recorded(term, environment, size, options, history, command)
                    .await
            }
        }
    }
}

/// How a command line is run on this machine.
///
/// Through a login shell, and both halves of that matter. A *shell*, because
/// the caller wrote one string with the quoting a shell understands, and that
/// is what the remote arm hands to `sshd` as well — two arms that parse the
/// same string differently would be a seam that only looks like one. A
/// *login* shell, because a launched application inherits almost no `PATH`:
/// without the profile, a program the person installed themselves is simply
/// not found, and the failure reads as "you have no tmux" to someone looking
/// at tmux.
///
/// The remote arm is not wrapped the same way, on purpose: there the
/// environment is what `ssh host command` gets, the one every SSH tool sees
/// and the person configures on that host. A login profile per command would
/// slow every poll and let a profile's banner into output that is parsed.
/// Both arms add the environment the session's shell was given: set here,
/// asked for there.
fn shell_command(command: &str, environment: &[(String, String)]) -> Command {
    with_environment(Command::through_shell(command), environment)
}

/// `command`, with each of `environment` set on it.
fn with_environment(command: Command, environment: &[(String, String)]) -> Command {
    environment.iter().fold(command, |command, (key, value)| command.env(key, value))
}

/// Where OpenSSH installs its SFTP server: macOS first, then the Linux
/// distributions' layouts.
#[cfg(not(windows))]
const LOCAL_SFTP_SERVERS: &[&str] = &[
    "/usr/libexec/sftp-server",
    "/usr/lib/openssh/sftp-server",
    "/usr/libexec/openssh/sftp-server",
    "/usr/lib/ssh/sftp-server",
];

/// This machine's SFTP server, if it has one. Found by path rather than by
/// `PATH`, because it is not a program anyone runs by name — `sshd` starts
/// it from a fixed location, and so do we.
fn local_sftp_server() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    #[cfg(not(windows))]
    let candidates = LOCAL_SFTP_SERVERS.iter().copied().map(PathBuf::from);
    #[cfg(windows)]
    let candidates = [
        ("SystemRoot", r"System32\OpenSSH\sftp-server.exe"),
        ("ProgramFiles", r"OpenSSH\sftp-server.exe"),
    ]
    .into_iter()
    .filter_map(|(directory, relative)| {
        let directory = PathBuf::from(std::env::var_os(directory)?);
        directory.is_absolute().then(|| directory.join(relative))
    });
    candidates.into_iter().find(|path| path.is_file())
}

/// A command's input and output, held open.
///
/// One type over two transports, which is the whole point: whatever speaks a
/// protocol through this was written once.
pub enum Channel {
    /// Optional so that closing can *take* the channel. `Shell::close`
    /// consumes it — which is right, because a closed channel is not a thing
    /// — while everything that speaks a protocol holds its stream by `&mut`.
    Remote(Option<Shell>),
    Local(Box<Stream>),
}

impl Channel {
    /// The next bytes the command wrote, or `None` once it will write no more.
    ///
    /// Anything on standard error is a failure rather than more output. A
    /// command being spoken to in a protocol answers on standard output; what
    /// it puts on the other stream is a complaint, and feeding that to a
    /// parser as though it were an answer is how a protocol error becomes a
    /// mystery.
    pub async fn read(&mut self) -> Result<Option<Vec<u8>>, ConnectionError> {
        match self {
            Self::Remote(shell) => match ended(shell)?.next_output().await {
                Some(Output::Stdout(bytes)) => Ok(Some(bytes)),
                Some(Output::Stderr(bytes)) => {
                    Err(ConnectionError::new(String::from_utf8_lossy(&bytes).trim()))
                }
                _ => Ok(None),
            },
            Self::Local(stream) => stream.read().await.map_err(ConnectionError::new),
        }
    }

    pub async fn write(&mut self, bytes: &[u8]) -> Result<(), ConnectionError> {
        match self {
            Self::Remote(shell) => {
                ended(shell)?.write(bytes.to_vec()).await.map_err(ConnectionError::new)
            }
            Self::Local(stream) => stream.write(bytes).await.map_err(ConnectionError::new),
        }
    }

    /// Ends the command and releases what held it open.
    pub async fn close(&mut self) {
        match self {
            // Nowhere to report a failure to: the caller is finished either
            // way, and a server that will not acknowledge a close has already
            // stopped being reachable.
            Self::Remote(shell) => {
                if let Some(shell) = shell.take() {
                    let _ = shell.close().await;
                }
            }
            Self::Local(stream) => stream.close().await,
        }
    }
}

/// The channel, unless it has already been closed.
fn ended(shell: &mut Option<Shell>) -> Result<&mut Shell, ConnectionError> {
    shell.as_mut().ok_or_else(|| ConnectionError::new("the channel has been closed"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forward::Forwards;

    async fn local_lease() -> Connection {
        let session = Local::new().open().await.expect("a local shell");
        session.connection().expect("a local session leases a connection")
    }

    #[tokio::test]
    async fn a_command_answers_with_its_output() {
        let output = local_lease().await.execute("echo leased").await.expect("echo runs");
        assert_eq!(output.status, Some(0));
        assert_eq!(output.text().trim(), "leased");
    }

    /// Running out of time is not cancellation, and says how long it waited.
    #[tokio::test]
    async fn a_command_that_runs_too_long_times_out() {
        let lease = local_lease().await;
        let command = if cfg!(windows) { "ping -n 6 127.0.0.1" } else { "sleep 5" };
        let result = lease.execute_within(command, Duration::from_millis(50)).await;
        assert!(matches!(result, Err(CordisError::TimedOut { millis: 50 })), "{result:?}");
    }

    /// A panic while the table was held does not leave a forward that can
    /// never be stopped.
    #[tokio::test]
    async fn a_poisoned_table_still_stops_a_forward() {
        let forwards = Arc::new(Forwards::on(local_lease().await));
        let forwarded = forwards.forward(4000).await.expect("a local forward");
        assert!(forwarded.already_local);

        let poisoner = Arc::clone(&forwards);
        let panicked = std::thread::spawn(move || poisoner.poison()).join();
        assert!(panicked.is_err());

        forwards.stop(4000);
        assert_eq!(forwards.len(), 0);
        assert!(forwards.forward(4001).await.is_ok());
    }
}
