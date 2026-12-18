//! Connecting, proving who you are, and holding a session open.
//!
//! The ordering that SSH requires — verify the host, then authenticate, then
//! open a channel — is carried by the types. There is no `Session` to open a
//! shell on until authentication has actually succeeded, so the sequence is
//! not a convention a caller can forget (law: explicit flow).

use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::auth::{Challenge, Method, Prompt, Prompter};
use crate::error::SshError;
use crate::greeting::{Heard, Listening};
use crate::host::{Endpoint, HostVerifier, Verdict};
use crate::key::{KeyError, KeyUnlocker, PrivateKey, Unlocking};
use crate::shell::{Shell, WindowSize};

/// Distinguishes one authenticated session from the next.
///
/// A consumer is handed a fresh wrapper every time it asks for the lease.
/// The wrappers are not the session: this number is, so a forward opened on
/// one wrapper is the same forward when the next wrapper arrives, and a
/// redial — a new session — is not.
fn next_session_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Bridges russh's callbacks onto our own policy interfaces.
struct ClientHandler {
    endpoint: Endpoint,
    verifier: Arc<dyn HostVerifier>,
    /// The verifier's authorities for this endpoint, asked once.
    authorities: Vec<String>,
    /// Set when the verifier refused, so the handshake error that follows can
    /// be reported as what it was rather than as a generic protocol failure.
    host_refused: Arc<AtomicBool>,
    farewell: Farewell,
}

/// The reason a server gave when it ended the connection
/// (`SSH_MSG_DISCONNECT`), kept so the failure it causes says it.
#[derive(Clone, Default)]
struct Farewell(Arc<Mutex<Option<String>>>);

impl Farewell {
    fn said(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// `error`, as the server's own reason when it gave one: a request
    /// that fails because the server already said goodbye fails for that.
    fn explain(&self, error: russh::Error) -> SshError {
        match self.said() {
            Some(said) => SshError::Disconnected { cause: format!("the server said: {said}") },
            None => error.into(),
        }
    }
}

impl russh::client::Handler for ClientHandler {
    type Error = SshError;

    async fn check_server_key(
        &mut self,
        key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let described = crate::host::describe(key, &self.endpoint, &self.authorities)?;
        match self.verifier.verify(&self.endpoint, &described).await {
            Verdict::Trusted => Ok(true),
            Verdict::Rejected => {
                self.host_refused.store(true, Ordering::SeqCst);
                Ok(false)
            }
        }
    }

    async fn auth_banner(
        &mut self,
        banner: &str,
        _session: &mut russh::client::Session,
    ) -> Result<(), Self::Error> {
        self.verifier.told(&self.endpoint, banner);
        Ok(())
    }

    async fn disconnected(
        &mut self,
        reason: russh::client::DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        match reason {
            russh::client::DisconnectReason::ReceivedDisconnect(info) => {
                let said: String = info.message.chars().filter(|c| !c.is_control()).collect();
                let said = said.trim();
                if !said.is_empty() {
                    *self.farewell.0.lock().unwrap_or_else(PoisonError::into_inner) =
                        Some(said.chars().take(400).collect());
                }
                Ok(())
            }
            russh::client::DisconnectReason::Error(error) => Err(error),
        }
    }
}

/// A connection whose host has been verified but which has not authenticated.
///
/// It cannot open a channel; that is the point.
pub struct Connection {
    handle: russh::client::Handle<ClientHandler>,
    endpoint: Endpoint,
    /// Hops this connection was reached through. They have to outlive the
    /// forwarded channel: dropping one closes every hop beyond it.
    jumps: Vec<Session>,
    farewell: Farewell,
    /// The address the socket reached, when it went straight there.
    address: Option<IpAddr>,
}

/// What an authentication attempt produced.
#[derive(Debug)]
pub enum Step {
    /// Authenticated. The connection has become a session.
    Authenticated(Session),
    /// The factor was accepted but the server wants another one — ordinary
    /// multi-factor, not a failure. Common wherever a cluster pairs a key
    /// with a one-time code.
    AnotherFactor { remaining: Vec<Method>, next: Connection },
    /// The attempt was refused. The connection survives, so a caller can let
    /// a person correct a typo without dialling again.
    Rejected { remaining: Vec<Method>, retry: Connection },
}

impl Connection {
    /// Reaches `endpoint` and verifies its host key.
    ///
    /// The verifier runs during the handshake, before any credential exists
    /// in this process's memory, let alone on the wire.
    pub async fn connect(
        endpoint: Endpoint,
        verifier: Arc<dyn HostVerifier>,
        config: Arc<russh::client::Config>,
    ) -> Result<Self, SshError> {
        let socket = tokio::net::TcpStream::connect((endpoint.host.as_str(), endpoint.port))
            .await
            .map_err(|error| SshError::Unreachable {
                endpoint: endpoint.to_string(),
                cause: error.to_string(),
            })?;
        if config.nodelay {
            let _ = socket.set_nodelay(true);
        }
        let address = socket.peer_addr().ok().map(|address| address.ip());
        Ok(Self::connect_over(endpoint, socket, verifier, config).await?.reached_at(address))
    }

    /// Reaches `endpoint` through an authenticated `jump`.
    ///
    /// The jump opens a `direct-tcpip` channel to the endpoint and the next
    /// handshake runs on that channel, which is what OpenSSH does for
    /// `ProxyJump`. The jump session is kept: the channel dies with it.
    /// Host verification still happens, against the endpoint being reached,
    /// before any credential for it is sent.
    pub async fn connect_through(
        jump: Session,
        endpoint: Endpoint,
        verifier: Arc<dyn HostVerifier>,
        config: Arc<russh::client::Config>,
    ) -> Result<Self, SshError> {
        let via = jump.endpoint.to_string();
        let channel = jump
            .handle
            .channel_open_direct_tcpip(&endpoint.host, u32::from(endpoint.port), "127.0.0.1", 0)
            .await
            .map_err(|error| SshError::Unreachable {
                endpoint: endpoint.to_string(),
                cause: format!("{via} refused to forward: {error}"),
            })?;

        let mut connection =
            Self::connect_over(endpoint, channel.into_stream(), verifier, config).await?;
        connection.jumps.push(jump);
        Ok(connection)
    }

    /// Connects over an existing stream rather than dialling.
    ///
    /// Exists because a transport is not always a TCP socket — an in-memory pipe in a test,
    /// a jump host's forwarded channel — and because dialling is the one part
    /// of a session that cannot be exercised in memory.
    pub async fn connect_over<S>(
        endpoint: Endpoint,
        stream: S,
        verifier: Arc<dyn HostVerifier>,
        config: Arc<russh::client::Config>,
    ) -> Result<Self, SshError>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let host_refused = Arc::new(AtomicBool::new(false));
        let farewell = Farewell::default();
        let authorities = verifier.authorities(&endpoint);
        let config = if authorities.is_empty() { config } else { asking_for_certificates(&config) };
        let handler = ClientHandler {
            endpoint: endpoint.clone(),
            verifier,
            authorities,
            host_refused: Arc::clone(&host_refused),
            farewell: farewell.clone(),
        };
        let (stream, heard) = Listening::new(stream);

        let handle = russh::client::connect_stream(config, stream, handler)
            .await
            .map_err(|error| classify_connect(error, &endpoint, &host_refused, &heard))?;

        Ok(Self { handle, endpoint, jumps: Vec::new(), farewell, address: None })
    }

    /// Says which address a stream opened elsewhere reached, as
    /// [`connect`](Self::connect) knows for its own socket: what a reconnect
    /// dials again to come back to the same machine behind a name that has
    /// several (round-robin DNS).
    pub fn reached_at(self, address: Option<IpAddr>) -> Self {
        Self { address, ..self }
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Asks the server what it will accept, without offering anything.
    ///
    /// This is how a caller can tell someone "this host wants a key and a
    /// one-time code" before asking them for either.
    pub async fn offered_methods(mut self, user: &str) -> Result<Step, SshError> {
        let result =
            self.handle.authenticate_none(user).await.map_err(|e| self.farewell.explain(e))?;
        self.concluded(result)
    }

    pub async fn password(mut self, user: &str, password: &str) -> Result<Step, SshError> {
        let result = self
            .handle
            .authenticate_password(user, password)
            .await
            .map_err(|e| self.farewell.explain(e))?;
        self.concluded(result)
    }

    /// Authenticates with a private key.
    ///
    /// The key is a [`PrivateKey`] the caller already read, not text: reading
    /// is where a key turns out to be unusable, and finding that out here
    /// would cost the connection this call consumes — and every credential
    /// that was going to be tried on it after this one.
    ///
    /// A locked key is unlocked through `unlocker`, and only when it has to
    /// be. OpenSSH's format keeps the public half readable, so the server is
    /// asked about it first and the person is asked only once the server has
    /// said yes. The other formats have nothing to ask the server with; a
    /// caller that wants a no to cost only that key opens them first with
    /// [`PrivateKey::opened`], and one that does not has them unlocked here.
    ///
    /// A person declining is [`SshError::Declined`]; every passphrase wrong
    /// is [`SshError::Key`]. Either way the connection is gone: once the
    /// server has been told a signature is coming, nothing else can be said
    /// on it.
    pub async fn private_key(
        mut self,
        user: &str,
        key: &PrivateKey,
        unlocker: Option<&dyn KeyUnlocker>,
    ) -> Result<Step, SshError> {
        if let Some(certificate) = key.certificate_data() {
            let ready = match (key.ready_key(), unlocker) {
                (Some(ready), _) => ready.clone(),
                (None, Some(unlocker)) => key.unlock(unlocker).await.map_err(unlocking_error)?,
                (None, None) => return Err(SshError::Key(KeyError::Locked)),
            };
            return self.sign_in_certified(user, ready, certificate.clone()).await;
        }
        if let Some(ready) = key.ready_key() {
            return self.sign_in(user, ready.clone()).await;
        }
        let Some(unlocker) = unlocker else {
            return Err(SshError::Key(KeyError::Locked));
        };

        let Some(public) = key.sealed_public_key() else {
            let ready = key.unlock(unlocker).await.map_err(unlocking_error)?;
            return self.sign_in(user, ready).await;
        };

        let hash = if matches!(public.algorithm(), russh::keys::Algorithm::Rsa { .. }) {
            self.handle
                .best_supported_rsa_hash()
                .await
                .map_err(|e| self.farewell.explain(e))?
                .flatten()
        } else {
            None
        };
        let mut signer = Unlock { key, unlocker };
        match self.handle.authenticate_publickey_with(user, public.clone(), hash, &mut signer).await
        {
            Ok(result) => self.concluded(result),
            Err(UnlockFailure::Unlocking(unlocking)) => Err(unlocking_error(unlocking)),
            Err(UnlockFailure::Signing(cause)) => Err(SshError::protocol(cause)),
            Err(UnlockFailure::Send) => Err(SshError::Disconnected {
                cause: self
                    .farewell
                    .said()
                    .map(|said| format!("the server said: {said}"))
                    .unwrap_or_else(|| "the connection closed mid-login".to_owned()),
            }),
        }
    }

    /// Logs in with a key this device holds and will not hand over
    /// (Decisions/0035): the server is shown its public half, and the device
    /// signs. A person who declines to unlock it has declined the login.
    pub async fn device_key(
        mut self,
        user: &str,
        key: &dyn crate::DeviceKey,
    ) -> Result<Step, SshError> {
        let public = crate::device_key::public(key)
            .map_err(|cause| SshError::Key(KeyError::Unsupported { what: cause }))?;
        let mut signer = Held(key);
        match self.handle.authenticate_publickey_with(user, public, None, &mut signer).await {
            Ok(result) => self.concluded(result),
            Err(UnlockFailure::Unlocking(unlocking)) => Err(unlocking_error(unlocking)),
            Err(UnlockFailure::Signing(cause)) => Err(SshError::protocol(cause)),
            Err(UnlockFailure::Send) => Err(SshError::Disconnected {
                cause: self
                    .farewell
                    .said()
                    .map(|said| format!("the server said: {said}"))
                    .unwrap_or_else(|| "the connection closed mid-login".to_owned()),
            }),
        }
    }

    /// The key's certificate offered, and the key signing for it.
    async fn sign_in_certified(
        mut self,
        user: &str,
        key: russh::keys::PrivateKey,
        certificate: russh::keys::Certificate,
    ) -> Result<Step, SshError> {
        let best_hash = self
            .handle
            .best_supported_rsa_hash()
            .await
            .map_err(|e| self.farewell.explain(e))?
            .flatten();
        let key = russh::keys::PrivateKeyWithHashAlg::new(Arc::new(key), best_hash);
        let result = self
            .handle
            .authenticate_openssh_cert(user, key, certificate)
            .await
            .map_err(|e| self.farewell.explain(e))?;
        self.concluded(result)
    }

    async fn sign_in(mut self, user: &str, key: russh::keys::PrivateKey) -> Result<Step, SshError> {
        let best_hash = self
            .handle
            .best_supported_rsa_hash()
            .await
            .map_err(|e| self.farewell.explain(e))?
            .flatten();

        let result = self
            .handle
            .authenticate_publickey(
                user,
                russh::keys::PrivateKeyWithHashAlg::new(Arc::new(key), best_hash),
            )
            .await
            .map_err(|e| self.farewell.explain(e))?;
        self.concluded(result)
    }

    /// Runs a keyboard-interactive exchange to whatever length the server
    /// drives it, asking `prompter` each round.
    pub async fn interactive(
        mut self,
        user: &str,
        prompter: &dyn Prompter,
    ) -> Result<Step, SshError> {
        use russh::client::KeyboardInteractiveAuthResponse as Response;

        let mut response = self
            .handle
            .authenticate_keyboard_interactive_start(user, None)
            .await
            .map_err(|e| self.farewell.explain(e))?;

        loop {
            match response {
                Response::Success => {
                    return Ok(Step::Authenticated(self.into_session()));
                }
                Response::Failure { remaining_methods, partial_success } => {
                    return self.concluded(russh::client::AuthResult::Failure {
                        remaining_methods,
                        partial_success,
                    });
                }
                Response::InfoRequest { prompts, .. } if prompts.is_empty() => {
                    // A round with no prompts is the server talking, not
                    // asking: PAM text such as "your password expires in 3
                    // days" arrives this way, typically once a code has
                    // already been accepted. RFC 4256 still wants a reply,
                    // and the reply is an answer with no fields. Nobody is
                    // asked, because there is nothing to answer — and asking
                    // would mistake the message for a question and read the
                    // empty answer as someone declining.
                    response = self
                        .handle
                        .authenticate_keyboard_interactive_respond(Vec::new())
                        .await
                        .map_err(|e| self.farewell.explain(e))?;
                }
                Response::InfoRequest { name, instructions, prompts } => {
                    let challenge = Challenge {
                        name,
                        instruction: instructions,
                        prompts: prompts
                            .into_iter()
                            .map(|p| Prompt { text: p.prompt, echo: p.echo })
                            .collect(),
                    };

                    let Some(answers) = prompter.answer(&challenge).await else {
                        // Declining is a decision, not a rejected credential.
                        // Reporting it as "authentication failed" would tell a
                        // person their password was wrong when they never gave
                        // one.
                        return Err(SshError::Declined);
                    };

                    response = self
                        .handle
                        .authenticate_keyboard_interactive_respond(answers)
                        .await
                        .map_err(|e| self.farewell.explain(e))?;
                }
            }
        }
    }

    fn into_session(self) -> Session {
        Session {
            handle: self.handle,
            endpoint: self.endpoint,
            jumps: self.jumps,
            id: next_session_id(),
            address: self.address,
            environment: Vec::new(),
        }
    }

    /// `result`, unless the server has said goodbye: a refusal it sends
    /// as it disconnects is the end of the connection, in its words, not
    /// a chance to try again on it.
    fn concluded(self, result: russh::client::AuthResult) -> Result<Step, SshError> {
        match (&result, self.farewell.said()) {
            (russh::client::AuthResult::Failure { .. }, Some(said)) => {
                Err(SshError::Disconnected { cause: format!("the server said: {said}") })
            }
            _ => Ok(self.step_from(result)),
        }
    }

    fn step_from(self, result: russh::client::AuthResult) -> Step {
        match result {
            russh::client::AuthResult::Success => Step::Authenticated(self.into_session()),
            russh::client::AuthResult::Failure { remaining_methods, partial_success } => {
                let remaining = remaining_methods.iter().map(|m| Method(String::from(m))).collect();
                if partial_success {
                    Step::AnotherFactor { remaining, next: self }
                } else {
                    Step::Rejected { remaining, retry: self }
                }
            }
        }
    }
}

/// Signs for a key that is unlocked only when the server asks for the
/// signature — which russh does only after the server accepted the key's
/// public half.
struct Unlock<'a> {
    key: &'a PrivateKey,
    unlocker: &'a dyn KeyUnlocker,
}

#[derive(Debug)]
enum UnlockFailure {
    Unlocking(Unlocking),
    Signing(String),
    Send,
}

impl From<russh::SendError> for UnlockFailure {
    fn from(_: russh::SendError) -> Self {
        Self::Send
    }
}

impl russh::Signer for Unlock<'_> {
    type Error = UnlockFailure;

    #[allow(clippy::manual_async_fn)] // the trait asks for a `Send` future by name
    fn auth_sign(
        &mut self,
        _: &russh::keys::agent::AgentIdentity,
        hash: Option<russh::keys::HashAlg>,
        to_sign: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        async move {
            let key = self.key.unlock(self.unlocker).await.map_err(UnlockFailure::Unlocking)?;
            let signature =
                crate::key::sign(&key, hash, &to_sign).map_err(UnlockFailure::Signing)?;
            // The signature follows the signed bytes as an SSH string, which
            // is what russh writes for a key it holds itself.
            let mut signed = to_sign;
            russh::keys::ssh_encoding::Encode::encode(signature.as_slice(), &mut signed)
                .map_err(|error| UnlockFailure::Signing(error.to_string()))?;
            Ok(signed)
        }
    }
}

/// A device key, signing through the device.
struct Held<'a>(&'a dyn crate::DeviceKey);

impl russh::Signer for Held<'_> {
    type Error = UnlockFailure;

    #[allow(clippy::manual_async_fn)] // the trait asks for a `Send` future by name
    fn auth_sign(
        &mut self,
        _: &russh::keys::agent::AgentIdentity,
        _: Option<russh::keys::HashAlg>,
        to_sign: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        async move {
            let signature =
                crate::device_key::ssh_signature(self.0, &to_sign).await.map_err(|error| {
                    match error {
                        KeyError::Locked => UnlockFailure::Unlocking(Unlocking::Declined),
                        other => UnlockFailure::Unlocking(Unlocking::Failed(other)),
                    }
                })?;
            let mut signed = to_sign;
            russh::keys::ssh_encoding::Encode::encode(signature.as_slice(), &mut signed)
                .map_err(|error| UnlockFailure::Signing(error.to_string()))?;
            Ok(signed)
        }
    }
}

/// Asks the far side to set `environment` on `channel` without waiting to
/// hear whether it did: a server sets only the names its `AcceptEnv` allows,
/// and one that refuses starts the same program.
async fn ask_for(
    channel: &russh::Channel<russh::client::Msg>,
    environment: &[(String, String)],
) -> Result<(), SshError> {
    for (name, value) in environment {
        channel
            .set_env(false, name.as_str(), value.as_str())
            .await
            .map_err(|error| SshError::ShellRefused { cause: error.to_string() })?;
    }
    Ok(())
}

fn unlocking_error(unlocking: Unlocking) -> SshError {
    match unlocking {
        // The same decision as walking away from an interactive prompt.
        Unlocking::Declined => SshError::Declined,
        Unlocking::Failed(error) => SshError::Key(error),
    }
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection").field("endpoint", &self.endpoint).finish()
    }
}

/// An authenticated session. Channels can be opened on it, and only on it.
pub struct Session {
    handle: russh::client::Handle<ClientHandler>,
    endpoint: Endpoint,
    /// Authenticated hops this session was reached through, nearest last.
    /// Dropping the session drops them, which closes the forwarded channels.
    jumps: Vec<Session>,
    id: u64,
    address: Option<IpAddr>,
    /// What every command channel asks the far side for.
    environment: Vec<(String, String)>,
}

impl Session {
    /// Variables every [`exec`](Self::exec) asks the far side for, as
    /// OpenSSH's `SendEnv` asks on each session: a command run beside a
    /// shell should read its output in the shell's locale, not the bare
    /// one `sshd` gives a session nobody asked a `LANG` for. Asked for and
    /// no more, as [`shell`](Self::shell)'s are.
    pub fn environment(mut self, environment: Vec<(String, String)>) -> Self {
        self.environment = environment;
        self
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// The address this session's socket reached, when it went straight
    /// there: which machine of a name that has several. `None` through a
    /// jump, a proxy or a tunnel.
    pub fn address(&self) -> Option<IpAddr> {
        self.address
    }

    /// Stable for this authenticated session, including across cloned leases.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Opens an interactive shell with a pseudo-terminal attached.
    ///
    /// `term` is what the far side will see in `$TERM`; it decides which
    /// escape sequences programs there will emit, so it must describe what
    /// the *consumer* can actually render, not what we wish it could.
    /// `environment` is asked for and no more: a server sets only the names
    /// its `AcceptEnv` allows, and says nothing about the rest.
    ///
    /// `command`, when given, runs on that terminal in the shell's place,
    /// as `ssh -t host command` runs it: the far side's shell reads the line,
    /// and the terminal ends when the command does.
    pub async fn shell(
        &self,
        term: &str,
        environment: &[(String, String)],
        size: WindowSize,
        command: Option<&str>,
    ) -> Result<Shell, SshError> {
        let mut channel = self
            .handle
            .channel_open_session()
            .await
            .map_err(|error| SshError::ShellRefused { cause: error.to_string() })?;

        // Empty terminal modes leaves the server at its own defaults, which is
        // what OpenSSH sends when it has nothing to override.
        channel
            .request_pty(true, term, size.columns, size.rows, size.pixels[0], size.pixels[1], &[])
            .await
            .map_err(|error| SshError::ShellRefused { cause: error.to_string() })?;
        confirm(&mut channel, "the pseudo-terminal").await?;
        ask_for(&channel, environment).await?;

        let what = match command {
            Some(command) => channel.exec(true, command).await.map(|()| "the command"),
            None => channel.request_shell(true).await.map(|()| "the shell"),
        }
        .map_err(|error| SshError::ShellRefused { cause: error.to_string() })?;
        confirm(&mut channel, what).await?;

        Ok(Shell { channel, size })
    }

    /// Opens a command channel without a PTY. Output is never mixed with a shell.
    ///
    /// The channel asks for the session's [`environment`](Self::environment)
    /// before the command starts.
    pub async fn exec(&self, command: &str) -> Result<Shell, SshError> {
        let mut channel = self.handle.channel_open_session().await?;
        ask_for(&channel, &self.environment).await?;
        channel.exec(true, command).await?;
        confirm(&mut channel, "the command").await?;
        Ok(Shell { channel, size: WindowSize::default() })
    }

    /// Opens a direct-tcpip channel to `host:port` as the server sees it.
    ///
    /// This is what `ssh -L` does for each accepted local connection
    /// (RFC 4254 §7): the bytes are a TCP stream, not a shell, and the
    /// server is the one that connects onward. Callers in this crate only
    /// ever ask for the server's own loopback.
    pub async fn direct_tcpip(&self, host: &str, port: u16) -> Result<Shell, SshError> {
        let channel = self
            .handle
            .channel_open_direct_tcpip(host, u32::from(port), "127.0.0.1", 0)
            .await
            .map_err(|error| SshError::ShellRefused { cause: error.to_string() })?;
        Ok(Shell { channel, size: WindowSize::default() })
    }

    /// Opens a channel on a named subsystem — a program the *server* chose
    /// for that name, such as its `sftp-server` for `sftp`. No PTY and no
    /// command line: nothing is parsed by a shell on the far side.
    pub async fn subsystem(&self, name: &str) -> Result<Shell, SshError> {
        let mut channel = self.handle.channel_open_session().await?;
        channel.request_subsystem(true, name).await?;
        confirm(&mut channel, &format!("the {name} subsystem")).await?;
        Ok(Shell { channel, size: WindowSize::default() })
    }

    /// Ends the session for everyone holding it, as [`disconnect`](Self::disconnect)
    /// does for its owner: every channel on it ends. What is done with a
    /// link found dead, rather than waiting for its keepalive.
    pub async fn abandon(&self) {
        let _ = self.handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
    }

    /// Ends the session, telling the server why.
    pub async fn disconnect(self) -> Result<(), SshError> {
        self.handle.disconnect(russh::Disconnect::ByApplication, "", "en").await.map_err(Into::into)
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("endpoint", &self.endpoint)
            .field("jumps", &self.jumps.len())
            .finish()
    }
}

/// A refused host key surfaces from russh as an ordinary handshake failure.
/// The flag the handler set is what tells the two apart, and a person needs
/// them told apart: one means "check the fingerprint", the other "try again".
/// A server that closed before identifying itself turned the connection
/// away, in its own words when it sent any: "wait", not "try again".
fn classify_connect(
    error: SshError,
    endpoint: &Endpoint,
    host_refused: &AtomicBool,
    heard: &Heard,
) -> SshError {
    if host_refused.load(Ordering::SeqCst) {
        return SshError::HostRejected { endpoint: endpoint.to_string() };
    }
    if !heard.identified() {
        return SshError::TurnedAway { endpoint: endpoint.to_string(), said: heard.said() };
    }
    match error {
        SshError::Protocol { cause } => {
            SshError::Unreachable { endpoint: endpoint.to_string(), cause }
        }
        other => other,
    }
}

/// Waits for the server to accept or refuse a channel request.
///
/// russh sends these requests without waiting, so without this a caller would
/// receive a `Shell` before the far side agreed there was one — and a server
/// that refused the pty would hand back a shell with no terminal rather than
/// an error. `want_reply` is only worth setting if someone reads the reply.
async fn confirm(
    channel: &mut russh::Channel<russh::client::Msg>,
    what: &str,
) -> Result<(), SshError> {
    loop {
        match channel.wait().await {
            Some(russh::ChannelMsg::Success) => return Ok(()),
            Some(russh::ChannelMsg::Failure) => {
                return Err(SshError::ShellRefused { cause: format!("server refused {what}") });
            }
            // Window adjustments can arrive before the reply.
            Some(_) => continue,
            None => {
                return Err(SshError::ShellRefused {
                    cause: format!("the channel closed before {what} was granted"),
                });
            }
        }
    }
}

/// `config`, also advertising the certificate form of each host key kind
/// it takes, so a server that has a host certificate presents it.
fn asking_for_certificates(config: &russh::client::Config) -> Arc<russh::client::Config> {
    use russh::SshId;
    use russh::keys::Algorithm;
    // russh's Config is not Clone: every field, copied.
    let mut config = russh::client::Config {
        client_id: match &config.client_id {
            SshId::Standard(id) => SshId::Standard(id.clone()),
            SshId::Raw(id) => SshId::Raw(id.clone()),
        },
        limits: config.limits.clone(),
        window_size: config.window_size,
        maximum_packet_size: config.maximum_packet_size,
        channel_buffer_size: config.channel_buffer_size,
        preferred: config.preferred.clone(),
        inactivity_timeout: config.inactivity_timeout,
        keepalive_interval: config.keepalive_interval,
        keepalive_max: config.keepalive_max,
        anonymous: config.anonymous,
        gex: config.gex.clone(),
        nodelay: config.nodelay,
    };
    let certifiable: Vec<Algorithm> = config
        .preferred
        .key
        .iter()
        .filter(|algorithm| {
            matches!(
                algorithm,
                Algorithm::Ed25519 | Algorithm::Ecdsa { .. } | Algorithm::Rsa { .. }
            )
        })
        .cloned()
        .collect();
    config.preferred.host_key_certificates = certifiable.into();
    Arc::new(config)
}
