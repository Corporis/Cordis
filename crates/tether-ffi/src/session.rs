//! A live session, as a Swift consumer holds it.
//!
//! The object is a handle, never a pointer: UniFFI owns the allocation and a
//! consumer holds a reference-counted proxy (spec §13). Nothing here can
//! panic across the seam — every fallible path returns [`TetherError`], and
//! the lock guards are scoped so a poisoned lock cannot unwind into Swift.

use std::sync::Arc;

use tether_core::local_shell::Command;
use tether_core::terminal::{Options, ScreenSize, Scroll};
use tether_core::{Credential, Dial, Ending, Local, SshClient, TerminalSession};

use crate::input::{Resolved, TerminalInput};
use crate::keys::{ForeignUnlocker, PassphrasePrompter};
use crate::screen::ScreenFrame;
use crate::{AuthPrompt, InteractivePrompter, TetherError};

/// What a host key looks like to an application being asked to trust it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct HostIdentity {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    /// The `SHA256:…` form a person compares against what their
    /// administrator published.
    pub fingerprint: String,
    /// The `authorized_keys` one-line form (`ssh-ed25519 AAAA…`), which is
    /// also what a `known_hosts` file holds after the host pattern. A
    /// verifier that stores keys rather than fingerprints needs this
    /// (`tether-ssh::HostKey::encoded`).
    pub encoded: Vec<u8>,
}

/// Asks the application whether a host may be talked to.
///
/// Upward, like the prompter, and for the same reason: only the application
/// knows what it has stored and what it may ask a person. It is called
/// during the handshake, before any credential exists on the wire — which is
/// the point of asking at all (spec §18).
#[uniffi::export(with_foreign)]
#[async_trait::async_trait]
pub trait HostTrust: Send + Sync {
    async fn trusts(&self, host: HostIdentity) -> bool;
}

/// Adapts the foreign trait to the one `tether-ssh` defines.
struct ForeignVerifier(Arc<dyn HostTrust>);

#[async_trait::async_trait]
impl tether_core::ssh::HostVerifier for ForeignVerifier {
    async fn verify(
        &self,
        endpoint: &tether_core::ssh::Endpoint,
        key: &tether_core::ssh::HostKey,
    ) -> tether_core::ssh::Verdict {
        let identity = HostIdentity {
            host: endpoint.host.clone(),
            port: endpoint.port,
            algorithm: key.algorithm.clone(),
            fingerprint: key.fingerprint.clone(),
            encoded: key.encoded.clone(),
        };
        if self.0.trusts(identity).await {
            tether_core::ssh::Verdict::Trusted
        } else {
            tether_core::ssh::Verdict::Rejected
        }
    }
}

/// Adapts the foreign prompter to the one `tether-ssh` defines.
struct ForeignPrompter(Arc<dyn InteractivePrompter>);

#[async_trait::async_trait]
impl tether_core::ssh::Prompter for ForeignPrompter {
    async fn answer(&self, challenge: &tether_core::ssh::Challenge) -> Option<Vec<String>> {
        let prompts = challenge
            .prompts
            .iter()
            .map(|prompt| AuthPrompt { text: prompt.text.clone(), echo: prompt.echo })
            .collect();

        let answers = self.0.answer(challenge.instruction.clone(), prompts).await;

        // An empty vector is how the foreign side says "the person declined".
        // Declining is a decision, not a rejected credential (spec §10). It
        // can only mean that: a round with nothing to answer never reaches a
        // prompter.
        if answers.is_empty() { None } else { Some(answers) }
    }
}

/// A credential to offer, in the order they are given.
#[derive(uniffi::Enum)]
pub enum Secret {
    Password {
        password: String,
    },
    /// PEM text, so a key held in a keychain item never has to be written to
    /// a file to be used.
    ///
    /// A key protected by a passphrase is unlocked with `passphrase` when one
    /// is given, and otherwise by asking `unlock` — only once the server has
    /// said it would take the key. With neither, it is left out and named in
    /// the error if the login fails.
    PrivateKey {
        pem: String,
        passphrase: Option<String>,
        unlock: Option<Arc<dyn PassphrasePrompter>>,
    },
    /// Answers whatever the server asks, for as many rounds as it asks.
    Interactive {
        prompter: Arc<dyn InteractivePrompter>,
    },
}

/// One hop in front of [`Destination`], authenticated on its own.
///
/// First to last is the order OpenSSH visits a `ProxyJump` list: each hop
/// is logged into before a channel to the next is opened. Its secrets are
/// not the destination's.
#[derive(uniffi::Record)]
pub struct Jump {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub secrets: Vec<Secret>,
}

/// Where to connect and as whom.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Destination {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// What the far side will see in `$TERM`. It decides which sequences
    /// remote programs emit, so it must describe what this frontend can
    /// actually draw.
    pub term: String,
    pub columns: u16,
    pub rows: u16,
    pub scrollback_lines: u32,
    pub history: Option<Arc<crate::SessionHistory>>,
}

/// Connects, authenticates and opens a shell.
///
/// Async all the way: a handshake is network-bound and a prompt is
/// person-bound, and neither may block a UI thread (spec §13).
///
/// `async_runtime = "tokio"` is load-bearing, not decoration. Without it
/// UniFFI polls the future on its own executor, where there is no reactor —
/// and the first socket this touches panics with "there is no reactor
/// running". It reaches a consumer as an opaque `rustPanic`, so the cost of
/// forgetting it is a crash with no useful error.
#[uniffi::export(async_runtime = "tokio")]
pub async fn connect(
    destination: Destination,
    trust: Arc<dyn HostTrust>,
    secrets: Vec<Secret>,
    jumps: Vec<Jump>,
) -> Result<Arc<Session>, TetherError> {
    connect_routes(destination, trust, secrets, vec![Route::jumps(jumps)]).await
}

/// Cancellation-aware entry point; the original connect remains source compatible.
#[uniffi::export(async_runtime = "tokio")]
pub async fn connect_cancellable(
    destination: Destination,
    trust: Arc<dyn HostTrust>,
    secrets: Vec<Secret>,
    jumps: Vec<Jump>,
    cancellation: Arc<crate::CancellationToken>,
) -> Result<Arc<Session>, TetherError> {
    connect_routes_cancellable(destination, trust, secrets, vec![Route::jumps(jumps)], cancellation)
        .await
}

/// One header a WebSocket route's upgrade request carries. Its value is
/// often a token: the SDK never logs it.
#[derive(Clone, uniffi::Record)]
pub struct RouteHeader {
    pub name: String,
    pub value: String,
}

/// One way to reach a [`Destination`] (Decisions/0024).
///
/// `proxy` is an `http://[user:password@]host[:port]` proxy that answers
/// `CONNECT`, or `None` to go direct. Which proxy applies is the
/// application's decision; the SDK reads no environment for it.
#[derive(uniffi::Enum)]
pub enum Route {
    /// TCP to the destination's own address.
    Direct { proxy: Option<String> },
    /// Through jump hosts, first to last; each logs in with its own secrets.
    Jumps { jumps: Vec<Jump> },
    /// A WebSocket whose binary messages carry the destination's SSH port —
    /// what an edge in front of the machine forwards. `https://` or
    /// `wss://`; plain `ws://` only to this machine.
    WebSocket { url: String, headers: Vec<RouteHeader>, proxy: Option<String> },
}

impl Route {
    fn jumps(jumps: Vec<Jump>) -> Self {
        if jumps.is_empty() { Self::Direct { proxy: None } } else { Self::Jumps { jumps } }
    }

    fn resolve(
        self,
        destination: &tether_core::ssh::Endpoint,
    ) -> Result<tether_core::Route, TetherError> {
        use tether_core::tunnel::{ProxyServer, Transport};
        let proxy = |text: Option<String>| -> Result<Option<ProxyServer>, TetherError> {
            text.filter(|text| !text.trim().is_empty())
                .map(|text| ProxyServer::parse(&text))
                .transpose()
                .map_err(Into::into)
        };
        Ok(match self {
            Self::Direct { proxy: None } => tether_core::Route::direct(),
            Self::Direct { proxy: Some(text) } => match proxy(Some(text))? {
                Some(server) => tether_core::Route::over(
                    Transport::tcp(destination.host.clone(), destination.port).proxy(Some(server)),
                ),
                None => tether_core::Route::direct(),
            },
            Self::Jumps { jumps } => tether_core::Route::through(
                jumps
                    .into_iter()
                    .map(|jump| tether_core::Jump {
                        endpoint: tether_core::ssh::Endpoint::new(jump.host, jump.port),
                        user: jump.user,
                        credentials: jump.secrets.into_iter().map(credential).collect(),
                    })
                    .collect(),
            ),
            Self::WebSocket { url, headers, proxy: text } => {
                let mut transport = Transport::websocket(&url)?;
                for header in headers {
                    transport = transport.header(header.name, header.value)?;
                }
                tether_core::Route::over(transport.proxy(proxy(text)?))
            }
        })
    }
}

/// Connects by the first of `routes` that reaches the destination.
///
/// The next route is tried only when one could not reach the far side. A
/// host key the application refuses, a refused login, or a gateway that
/// wants a sign-in ([`TetherError::SignInRequired`]) ends the attempt where
/// it stands. [`Session::route`] says which route carried the session.
#[uniffi::export(async_runtime = "tokio")]
pub async fn connect_routes(
    destination: Destination,
    trust: Arc<dyn HostTrust>,
    secrets: Vec<Secret>,
    routes: Vec<Route>,
) -> Result<Arc<Session>, TetherError> {
    let size = ScreenSize::new(destination.columns, destination.rows);
    let verifier = Arc::new(ForeignVerifier(trust));
    let endpoint = tether_core::ssh::Endpoint::new(destination.host, destination.port);
    let routes =
        routes.into_iter().map(|route| route.resolve(&endpoint)).collect::<Result<Vec<_>, _>>()?;

    let session = Dial::new(endpoint, destination.user)
        .verifier(verifier)
        .routes(routes)
        .term(destination.term)
        .size(size)
        .options(Options { scrollback_lines: destination.scrollback_lines as usize })
        .history(destination.history.map(|h| h.inner.clone()))
        .connect(secrets.into_iter().map(credential).collect())
        .await?;

    Ok(Arc::new(Session { inner: session }))
}

/// [`connect_routes`], cancellable.
#[uniffi::export(async_runtime = "tokio")]
pub async fn connect_routes_cancellable(
    destination: Destination,
    trust: Arc<dyn HostTrust>,
    secrets: Vec<Secret>,
    routes: Vec<Route>,
    cancellation: Arc<crate::CancellationToken>,
) -> Result<Arc<Session>, TetherError> {
    tokio::select! {
        biased;
        _ = cancellation.inner.cancelled() => Err(TetherError::Cancelled),
        result = connect_routes(destination, trust, secrets, routes) => result,
    }
}

fn credential(secret: Secret) -> Credential {
    match secret {
        Secret::Password { password } => Credential::Password(password),
        Secret::PrivateKey { pem, passphrase, unlock } => Credential::PrivateKey {
            pem,
            passphrase,
            unlock: unlock
                .map(|p| Arc::new(ForeignUnlocker(p)) as Arc<dyn tether_core::ssh::KeyUnlocker>),
        },
        Secret::Interactive { prompter } => {
            Credential::Interactive(Arc::new(ForeignPrompter(prompter)))
        }
    }
}

/// Where a shell on this machine starts, and what it should believe it is
/// running on.
///
/// No host, no user and no credential, and that absence is the design rather
/// than an omission: there is no handshake with the machine the application
/// is already running on. What comes back is the same [`Session`] a remote
/// connection returns, so nothing above this point has two paths to maintain.
#[derive(Debug, Clone, uniffi::Record)]
pub struct LocalShell {
    /// Where the shell starts. The person's home directory when absent,
    /// which is what a shell would have chosen anyway.
    pub directory: Option<String>,
    /// What the shell will see in `$TERM`. It decides which sequences
    /// programs emit, so it must describe what this frontend can actually
    /// draw.
    pub term: String,
    pub columns: u16,
    pub rows: u16,
    pub scrollback_lines: u32,
    /// The shell program to run — `pwsh`, `powershell`, `cmd`, or anything
    /// else on this machine's `PATH`.
    ///
    /// `None` is the platform default: the person's login shell on Unix,
    /// `pwsh` → `powershell` → `cmd` on Windows. A settings surface is what
    /// fills this in; the SDK does not know which one a consumer offers.
    pub shell: Option<String>,
    pub history: Option<Arc<crate::SessionHistory>>,
}

/// Whether this platform lets an application start a shell.
///
/// A question, so a consumer can leave the feature out of its interface
/// rather than offer one that always refuses. iOS answers `false`: there is
/// no `fork`/`exec` outside the sandbox, and that is the system's decision,
/// not a setting.
#[uniffi::export]
pub fn local_shell_available() -> bool {
    tether_core::local_shell::is_available()
}

/// Opens a shell on this machine.
///
/// `async` although nothing here waits on a network: the session it returns
/// spawns a pump task, and `async_runtime = "tokio"` is what puts this call
/// inside a runtime that has one. Without it UniFFI polls on its own
/// executor, where there is no reactor, and the failure reaches a consumer as
/// an opaque `rustPanic`.
#[uniffi::export(async_runtime = "tokio")]
pub async fn open_local(shell: LocalShell) -> Result<Arc<Session>, TetherError> {
    open_local_with_arguments(shell, Vec::new()).await
}

/// A local program with explicit arguments; consumers need not construct a command line.
#[uniffi::export(async_runtime = "tokio")]
pub async fn open_local_with_arguments(
    shell: LocalShell,
    arguments: Vec<String>,
) -> Result<Arc<Session>, TetherError> {
    let size = ScreenSize::new(shell.columns, shell.rows);

    let mut command = match shell.shell.as_deref().map(str::trim) {
        Some(program) if !program.is_empty() => Command::shell(program),
        _ => Command::login_shell(),
    };
    for argument in arguments {
        command = command.arg(argument);
    }
    if !shell.term.is_empty() {
        command = command.term(shell.term);
    }

    let mut local = Local::running(command)
        .size(size)
        .options(Options { scrollback_lines: shell.scrollback_lines as usize })
        .history(shell.history.map(|h| h.inner.clone()));

    // A local shell starts in the user's home, regardless of the working
    // directory inherited by an app launched from Finder or the Dock.
    let directory = shell
        .directory
        .filter(|path| !path.is_empty())
        .or_else(|| std::env::var("HOME").ok().filter(|path| path.starts_with('/')));
    if let Some(directory) = directory {
        local = local.directory(directory);
    }

    Ok(Arc::new(Session { inner: local.open().await? }))
}

/// Whether `ssh -O check` says a multiplexing master is already running
/// for this config alias.
///
/// A live master is a handshake that has already been spent. The
/// application attaches through OpenSSH instead of offering credentials
/// again.
#[uniffi::export(async_runtime = "tokio")]
pub async fn ssh_master_running(target: String) -> bool {
    SshClient::new(target).master_running().await
}

/// Opens a shell by asking the OpenSSH client, typically a ControlMaster.
#[uniffi::export(async_runtime = "tokio")]
pub async fn connect_over_ssh_client(
    target: String,
    shell: LocalShell,
) -> Result<Arc<Session>, TetherError> {
    let size = ScreenSize::new(shell.columns, shell.rows);
    let session = SshClient::new(target)
        .connect_recorded(
            shell.term,
            size,
            Options { scrollback_lines: shell.scrollback_lines as usize },
            shell.history.map(|h| h.inner.clone()),
        )
        .await
        .map_err(|error| TetherError::ShellRefused { cause: error.cause })?;
    Ok(Arc::new(Session { inner: session }))
}

/// Cancellation-aware attach; the original remains source compatible.
#[uniffi::export(async_runtime = "tokio")]
pub async fn connect_over_ssh_client_cancellable(
    target: String,
    shell: LocalShell,
    cancellation: Arc<crate::CancellationToken>,
) -> Result<Arc<Session>, TetherError> {
    tokio::select! {
        biased;
        _ = cancellation.inner.cancelled() => Err(TetherError::Cancelled),
        result = connect_over_ssh_client(target, shell) => result,
    }
}

/// The system's OpenSSH client, aimed at one target: a config alias, or
/// a host with the options that reach it (`-p 2222`, `-o ControlPath=…`).
/// Every invocation carries `args`, so one master serves them all.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OpenSsh {
    pub target: String,
    pub args: Vec<String>,
}

impl OpenSsh {
    fn client(&self) -> SshClient {
        SshClient::new(self.target.clone()).args(self.args.iter().cloned())
    }
}

/// What `ssh -G` resolves an [`OpenSsh`] to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OpenSshConfig {
    pub hostname: String,
    pub user: String,
    pub port: u16,
    pub control_path: Option<String>,
    pub control_persist: bool,
}

/// One environment variable for a program this starts.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EnvVar {
    pub key: String,
    pub value: String,
}

/// The `ssh` program this runs, by path when the platform has one.
#[uniffi::export]
pub fn openssh_program() -> String {
    SshClient::new("").program_path().to_owned()
}

/// What the configuration makes of the target; `None` when `ssh` could
/// not say, or is not here.
#[uniffi::export(async_runtime = "tokio")]
pub async fn openssh_resolve(ssh: OpenSsh) -> Option<OpenSshConfig> {
    let config = ssh.client().resolve().await?;
    Some(OpenSshConfig {
        hostname: config.hostname,
        user: config.user,
        port: config.port,
        control_path: config.control_path,
        control_persist: config.control_persist,
    })
}

/// Whether a master for this target will take another session.
#[uniffi::export(async_runtime = "tokio")]
pub async fn openssh_master_running(ssh: OpenSsh) -> bool {
    ssh.client().master_running().await
}

/// Logs in with the system's `ssh` and leaves a master for every session
/// after. Its questions go to the `SSH_ASKPASS` program `environment`
/// names; `idle_seconds` is how long a master the configuration does not
/// keep stays after its last session.
#[uniffi::export(async_runtime = "tokio")]
pub async fn openssh_start_master(
    ssh: OpenSsh,
    environment: Vec<EnvVar>,
    idle_seconds: u64,
    cancellation: Arc<crate::CancellationToken>,
) -> Result<(), TetherError> {
    let environment: Vec<(String, String)> =
        environment.into_iter().map(|var| (var.key, var.value)).collect();
    let client = ssh.client();
    tokio::select! {
        biased;
        _ = cancellation.inner.cancelled() => Err(TetherError::Cancelled),
        result = client.start_master(&environment, std::time::Duration::from_secs(idle_seconds)) => {
            result.map_err(|error| TetherError::OpenSshLogin { cause: error.cause })
        }
    }
}

/// A shell through the master [`openssh_start_master`] left, or one a
/// terminal did.
#[uniffi::export(async_runtime = "tokio")]
pub async fn connect_over_openssh_cancellable(
    ssh: OpenSsh,
    shell: LocalShell,
    cancellation: Arc<crate::CancellationToken>,
) -> Result<Arc<Session>, TetherError> {
    let size = ScreenSize::new(shell.columns, shell.rows);
    let attach = ssh.client().connect_recorded(
        shell.term,
        size,
        Options { scrollback_lines: shell.scrollback_lines as usize },
        shell.history.map(|h| h.inner.clone()),
    );
    tokio::select! {
        biased;
        _ = cancellation.inner.cancelled() => Err(TetherError::Cancelled),
        result = attach => result
            .map(|inner| Arc::new(Session { inner }))
            .map_err(|error| TetherError::ShellRefused { cause: error.cause }),
    }
}

/// Where to put the viewport over the scrollback.
///
/// Named by intent, not by line arithmetic: how much a page is depends on the
/// screen, and a frontend that computed it would have to ask for the size and
/// could get a different answer than the engine uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ScrollTo {
    /// Positive goes back into history, negative comes forward.
    Lines {
        count: i32,
    },
    PageUp,
    PageDown,
    Oldest,
    Live,
}

/// Why a session stopped.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SessionEnding {
    Exited { status: u32 },
    Closed,
    Lost { cause: String },
}

/// One colour, as the far side will be told it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ColorValue {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

/// What a consumer draws with, for the questions the far side asks.
///
/// Not the screen: cells still report colour *names*, and what `red` looks
/// like stays the consumer's business (spec §12). This is the answer to
/// `OSC 11 ; ?` — "what is your background?" — which only whoever draws can
/// give. A program that asks and hears nothing assumes the terminal is dark
/// and paints its own theme over every cell, which is how a light window
/// ends up black.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TerminalPalette {
    pub foreground: ColorValue,
    pub background: ColorValue,
    pub cursor: ColorValue,
    /// The sixteen ANSI colours: eight normal, then eight bright. Any other
    /// length is refused rather than padded — a palette that is not sixteen
    /// colours is a mistake on the consumer's side, not a default.
    pub ansi: Vec<ColorValue>,
}

impl TerminalPalette {
    fn resolve(self) -> Result<tether_core::terminal::Palette, TetherError> {
        use tether_core::terminal::Rgb;
        let ansi: Vec<Rgb> =
            self.ansi.into_iter().map(|c| Rgb::new(c.red, c.green, c.blue)).collect();
        let ansi: [Rgb; 16] = ansi.try_into().map_err(|_| TetherError::Protocol {
            cause: "A palette needs sixteen ANSI colours".into(),
        })?;
        Ok(tether_core::terminal::Palette {
            foreground: Rgb::new(self.foreground.red, self.foreground.green, self.foreground.blue),
            background: Rgb::new(self.background.red, self.background.green, self.background.blue),
            cursor: Rgb::new(self.cursor.red, self.cursor.green, self.cursor.blue),
            ansi,
        })
    }
}

/// A live terminal session.
#[derive(uniffi::Object)]
pub struct Session {
    inner: TerminalSession,
}

impl Session {
    pub(crate) fn wrap(inner: TerminalSession) -> Arc<Self> {
        Arc::new(Self { inner })
    }
}

/// Tokio again, for the same reason: `await_change` parks on a watch channel
/// that the pump task wakes, and the pump only exists inside a runtime.
#[uniffi::export(async_runtime = "tokio")]
impl Session {
    pub fn connection(&self) -> Option<Arc<crate::RemoteConnection>> {
        self.inner.connection().map(crate::RemoteConnection::from_connection)
    }

    /// Which of the routes given to `connect_routes` carried this session,
    /// counting from zero. `None` for a session that was not dialled.
    pub fn route(&self) -> Option<u32> {
        self.inner.route().and_then(|route| u32::try_from(route).ok())
    }

    /// The local shell's tty path, for matching tmux clients to this tab.
    pub fn terminal_name(&self) -> Option<String> {
        self.inner.terminal_name().map(str::to_owned)
    }

    /// The local shell's live working directory, if available.
    pub fn local_process_id(&self) -> Option<u32> {
        self.inner.local_process_id()
    }

    pub fn current_directory(&self) -> Option<String> {
        self.inner.current_directory()
    }

    /// Tells the engine what this consumer draws with, so that a program
    /// asking for a colour is answered.
    ///
    /// Settable at any time: a person switching their window to light is the
    /// same question being asked again. `None` goes back to saying nothing.
    pub fn set_palette(&self, palette: Option<TerminalPalette>) -> Result<(), TetherError> {
        let resolved = palette.map(TerminalPalette::resolve).transpose()?;
        self.inner.set_palette(resolved);
        Ok(())
    }

    /// Everything needed to draw the screen once.
    pub fn frame(&self) -> ScreenFrame {
        ScreenFrame::of(&self.inner.screen(), self.inner.title())
    }

    /// What changed since the last call. Rows that did not change are absent.
    pub fn update(&self) -> crate::FrameUpdate {
        crate::FrameUpdate::from_delta(&self.inner.take_frame_delta())
    }

    pub fn checkpoint_history(&self) {
        self.inner.checkpoint_history();
    }

    pub fn history_error(&self) -> Option<String> {
        self.inner.history_error()
    }

    /// Text a remote program asked to place on the local clipboard (`OSC 52`).
    ///
    /// `None` when it asked for nothing since the last call. A program that
    /// asked to *read* the clipboard is refused: the clipboard belongs to
    /// the machine the person is using, and remote data is untrusted.
    pub fn take_clipboard(&self) -> Option<String> {
        self.inner.take_clipboard()
    }

    /// Drops scrollback above `keep` lines for the rest of this session.
    pub fn release_history(&self, keep: u32) {
        self.inner.release_history(keep as usize);
    }

    /// Stops reading the far side until [`resume`](Self::resume).
    pub fn pause(&self) {
        self.inner.pause();
    }

    /// Reads the far side again.
    pub fn resume(&self) {
        self.inner.resume();
    }

    /// What the text at a cell names, if anything, and where it is drawn.
    /// Asked when a person points, not every frame.
    pub fn link_at(&self, row: u16, column: u16) -> Option<crate::TerminalLink> {
        self.inner
            .link_at(tether_core::terminal::Position::new(row, column))
            .map(crate::TerminalLink::from)
    }

    /// The directory the shell last reported, if it reports one.
    pub fn working_directory(&self) -> Option<String> {
        self.inner.working_directory()
    }

    /// Waits until the screen changed, returning `false` once the session has
    /// ended and never will again.
    ///
    /// A frontend's repaint loop is `while await session.awaitChange() { … }`:
    /// it costs nothing while the screen is still, and wakes on the first
    /// byte. Polling on a timer would either lag or burn a core.
    pub async fn await_change(&self) -> bool {
        self.inner.changed().await
    }

    /// Sends something the person did.
    ///
    /// Encoding happens on the Rust side, against the modes the *remote*
    /// program set — which is why a frontend sends a key rather than bytes
    /// (spec §12).
    pub fn send(&self, input: TerminalInput) -> Result<(), TetherError> {
        match input.resolve() {
            Resolved::Encoded(input) => self.inner.send(&input).map_err(Into::into),
            // Nothing to send is not an error: a key with no text and no
            // encoding is a key this terminal has no bytes for.
            Resolved::Literal(text) if text.is_empty() => Ok(()),
            Resolved::Literal(text) => self.inner.write(text.into_bytes()).map_err(Into::into),
        }
    }

    /// Routes wheel notches to the remote mouse protocol or local scrollback.
    /// Positive lines scroll down; local forces scrollback even in mouse mode.
    pub fn wheel(&self, lines: i32, row: u16, column: u16, local: bool) -> Result<(), TetherError> {
        self.inner.wheel(lines, row, column, local).map_err(Into::into)
    }

    /// Moves the viewport over the scrollback.
    ///
    /// Nothing to report: the engine clamps at both ends, so a wheel at the
    /// end of its travel is a no-op rather than an error a frontend has to
    /// handle on every notch.
    pub fn scroll(&self, to: ScrollTo) {
        self.inner.scroll(match to {
            ScrollTo::Lines { count } => Scroll::Lines(count),
            ScrollTo::PageUp => Scroll::PageUp,
            ScrollTo::PageDown => Scroll::PageDown,
            ScrollTo::Oldest => Scroll::Oldest,
            ScrollTo::Live => Scroll::Live,
        });
    }

    /// Tells both the engine and the far side that the window changed size.
    pub fn resize(&self, columns: u16, rows: u16) -> Result<(), TetherError> {
        self.inner.resize(ScreenSize::new(columns, rows)).map_err(Into::into)
    }

    /// `null` while the session is still running.
    pub fn ending(&self) -> Option<SessionEnding> {
        self.inner.ending().map(|ending| match ending {
            Ending::Exited(status) => SessionEnding::Exited { status },
            Ending::Closed => SessionEnding::Closed,
            Ending::Lost(cause) => SessionEnding::Lost { cause },
        })
    }

    /// Ends the session. Idempotent, because a frontend closing a window
    /// cannot easily know whether the far side got there first.
    pub fn close(&self) {
        self.inner.close_in_place();
    }
}
