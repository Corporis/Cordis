//! Getting from a hostname to a running session.
//!
//! `cordis-ssh` exposes authentication as a state machine, one credential at
//! a time, because that is what the protocol is. A consumer almost never
//! wants to drive it — what a terminal application has is "this host, this
//! user, these credentials, give me a shell", and the branching in between is
//! ceremony it should not have to reimplement.
//!
//! This module is that ceremony, written once. It is the whole justification
//! for a composition crate: nothing here is new capability, all of it is
//! capability that was awkward to reach (spec §16).

use std::sync::Arc;
use std::time::Duration;

use cordis_ssh::{
    Connection, DeviceKey, Endpoint, HostVerifier, KeyError, KeyUnlocker, PrivateKey, Prompter,
    SshError, Step, WindowSize,
};
use cordis_terminal::{Options, ScreenSize};
use cordis_tunnel::{Transport, TunnelError};

use crate::session::TerminalSession;

/// Something to authenticate with.
///
/// A list of these rather than one, because multi-factor is the arrangement
/// this project exists for: a key *and* a one-time code is two credentials
/// and one login, not two logins (spec §10).
pub enum Credential {
    Password(String),
    /// PEM text, not a path and not a parsed key: a caller's key may live in
    /// a keychain item that never touches the filesystem.
    ///
    /// A key protected by a passphrase is unlocked with `passphrase` when one
    /// is given, and otherwise through `unlock` — asked only once the server
    /// has said it would take the key. With neither, it is left out.
    PrivateKey {
        pem: String,
        passphrase: Option<String>,
        unlock: Option<Arc<dyn KeyUnlocker>>,
        /// The key's OpenSSH certificate (`*-cert.pub`), offered in its place
        /// (Decisions/0036). One for another key, or unreadable, is left out
        /// and the key offered bare.
        certificate: Option<String>,
    },
    /// A key this device holds and signs with, never handing it over
    /// (Decisions/0035): a Secure Enclave key, say.
    DeviceKey(Arc<dyn DeviceKey>),
    /// Answers whatever the server asks, for as many rounds as it asks.
    Interactive(Arc<dyn Prompter>),
}

impl std::fmt::Debug for Credential {
    /// Hand-written so a `Debug` line can never print key material. The
    /// variant is diagnostic; its contents are a secret (spec §18).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Password(_) => "Password",
            Self::PrivateKey { .. } => "PrivateKey",
            Self::DeviceKey(_) => "DeviceKey",
            Self::Interactive(_) => "Interactive",
        };
        write!(f, "Credential::{name}")
    }
}

/// A private key left out of a login, and why.
///
/// Named by where it sat in the credentials the caller gave, counting from
/// zero: the caller built that list, so it knows which file or keychain item
/// that was — a name this crate never learns (spec §4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedKey {
    pub position: usize,
    /// `SHA256:…`, when the key could be read far enough to have one.
    pub fingerprint: Option<String>,
    pub problem: KeyError,
}

/// What went wrong between a hostname and a shell.
#[derive(Debug, thiserror::Error)]
pub enum DialError {
    /// Every credential was offered and the server took none of them.
    ///
    /// Carries what the server said it would still accept, so a consumer can
    /// tell a person "this host wants a key" rather than "login failed" —
    /// and the keys that were never offered, because "your key was not used,
    /// and here is why" is often the whole story.
    #[error("authentication failed; the server still wants: {}", .remaining.join(", "))]
    Refused { remaining: Vec<String>, skipped: Vec<SkippedKey> },

    /// No credential could be used: every one given was a key that could not
    /// be read, or a key's passphrase was wrong every time it was asked for.
    /// The server was not refused anything; this side had nothing to offer.
    #[error("no credential could be used")]
    Unusable { skipped: Vec<SkippedKey> },

    /// Credentials ran out while the server was still asking for factors.
    /// Different from [`Self::Refused`]: what was offered was *accepted*.
    #[error("the server accepted that factor and wants another: {}", .remaining.join(", "))]
    MoreFactorsNeeded { remaining: Vec<String> },

    /// No credential was supplied at all.
    #[error("no credentials were offered")]
    NothingToOffer,

    /// A route's transport could not be used, for a reason trying another
    /// route would not fix: it wants a sign-in, or its address is wrong.
    /// A transport that is merely unreachable is [`SshError::Unreachable`],
    /// as a socket that is unreachable always was.
    #[error(transparent)]
    Transport(TunnelError),

    #[error(transparent)]
    Ssh(#[from] SshError),
}

/// One way to reach the destination.
///
/// The first machine in the route — the first jump, or the destination when
/// there is none — is reached over `transport`, or over TCP to its own
/// address when that is `None`; each jump after it forwards a channel to
/// the next (Decisions/0019). Host keys are checked against the machine's
/// own [`Endpoint`], never against what carried the bytes, so a machine is
/// the same machine whichever route reached it (Decisions/0024).
#[derive(Debug, Default)]
pub struct Route {
    pub transport: Option<Transport>,
    pub jumps: Vec<Jump>,
}

impl Route {
    /// Straight to the destination's address.
    pub fn direct() -> Self {
        Self::default()
    }

    /// Through jump hosts, first to last.
    pub fn through(jumps: Vec<Jump>) -> Self {
        Self { transport: None, jumps }
    }

    /// Over a transport that ends at the destination's SSH port.
    pub fn over(transport: Transport) -> Self {
        Self { transport: Some(transport), jumps: Vec::new() }
    }

    /// The route in words, for logs and messages. No secret is in it.
    pub fn describe(&self, destination: &Endpoint) -> String {
        let first = match (&self.transport, self.jumps.first()) {
            (Some(transport), _) => transport.describe(),
            (None, Some(jump)) => jump.endpoint.to_string(),
            (None, None) => destination.to_string(),
        };
        if self.jumps.is_empty() {
            first
        } else {
            let rest: Vec<String> =
                self.jumps.iter().skip(1).map(|jump| jump.endpoint.to_string()).collect();
            let mut hops = vec![first];
            hops.extend(rest);
            hops.push(destination.to_string());
            hops.join(" → ")
        }
    }
}

/// How long opening the first stream of a route may take: the socket, a
/// proxy, TLS and a WebSocket upgrade. Not the handshake after it, which
/// may wait on a person deciding whether to trust a host key.
const REACH_TIMEOUT: Duration = Duration::from_secs(20);

/// How often a login's link is probed, and how many probes may go
/// unanswered before it is dead: what both SSH clients are told. A link
/// that died quietly holds its terminals without output until then, so
/// this is how long a person waits to be told: half a minute or so.
pub(crate) const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
pub(crate) const KEEPALIVE_MISSES: usize = 2;

/// How to reach a host and what to become once there.
///
/// A builder because the required parts (where, who) and the tuning (what
/// `$TERM` claims, how much scrollback) have very different lifetimes in a
/// consumer's code.
pub struct Jump {
    pub endpoint: Endpoint,
    pub user: String,
    pub credentials: Vec<Credential>,
}

impl std::fmt::Debug for Jump {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Jump")
            .field("endpoint", &self.endpoint)
            .field("user", &self.user)
            .field("credentials", &self.credentials.len())
            .finish()
    }
}

pub struct Dial {
    endpoint: Endpoint,
    user: String,
    verifier: Arc<dyn HostVerifier>,
    config: Arc<cordis_ssh::Config>,
    term: String,
    environment: Vec<(String, String)>,
    size: ScreenSize,
    options: Options,
    route: Route,
    reach_timeout: Duration,
    history: Option<crate::history::HistoryArchive>,
    command: Option<String>,
}

impl Dial {
    /// Starts a dial that will refuse every host key.
    ///
    /// [`cordis_ssh::RejectAll`] is the default on purpose: a consumer must
    /// decide what trust means before a credential can leave this process
    /// (spec §18). There is no trust-all convenience to reach for.
    pub fn new(endpoint: Endpoint, user: impl Into<String>) -> Self {
        Self {
            endpoint,
            user: user.into(),
            verifier: Arc::new(cordis_ssh::RejectAll),
            config: Arc::new(Self::transport()),
            // `xterm-256color` is what the far side will believe it is
            // talking to. It must describe what a consumer can actually
            // render; a frontend that cannot do 256 colours should say so.
            term: "xterm-256color".to_owned(),
            environment: Vec::new(),
            size: ScreenSize::new(80, 24),
            options: Options::default(),
            history: None,
            command: None,
            route: Route::direct(),
            reach_timeout: REACH_TIMEOUT,
        }
    }

    /// The transport's defaults, plus a keepalive. Without one a link that
    /// dies quietly — the machine slept, a NAT forgot the flow — is never
    /// noticed: the session reads nothing and reports nothing, and a person
    /// sees a terminal that has stopped answering. Thirty seconds between
    /// probes and three missed answers is what OpenSSH users set
    /// (`ServerAliveInterval`); a consumer passes its own to [`config`](Self::config).
    fn transport() -> cordis_ssh::Config {
        cordis_ssh::Config {
            keepalive_interval: Some(KEEPALIVE_INTERVAL),
            keepalive_max: KEEPALIVE_MISSES,
            ..cordis_ssh::Config::default()
        }
    }

    /// Reach the destination through these jump hosts in order.
    pub fn through(self, jumps: Vec<Jump>) -> Self {
        self.route(Route::through(jumps))
    }

    /// The route selected for this connection.
    pub fn route(mut self, route: Route) -> Self {
        self.route = route;
        self
    }

    /// How long the selected route's first stream may take to open.
    pub fn reach_timeout(mut self, timeout: Duration) -> Self {
        self.reach_timeout = timeout;
        self
    }

    pub fn verifier(mut self, verifier: Arc<dyn HostVerifier>) -> Self {
        self.verifier = verifier;
        self
    }

    pub fn config(mut self, config: Arc<cordis_ssh::Config>) -> Self {
        self.config = config;
        self
    }

    /// What the far side will see in `$TERM`.
    pub fn term(mut self, term: impl Into<String>) -> Self {
        self.term = term.into();
        self
    }

    /// Variables asked of the far side for the shell, which sets the ones
    /// its server accepts — and for every command run on the lease after.
    pub fn environment(mut self, environment: Vec<(String, String)>) -> Self {
        self.environment = environment;
        self
    }

    pub fn size(mut self, size: ScreenSize) -> Self {
        self.size = size;
        self
    }

    pub fn history(mut self, history: Option<crate::history::HistoryArchive>) -> Self {
        self.history = history;
        self
    }

    pub fn options(mut self, options: Options) -> Self {
        self.options = options;
        self
    }

    /// A command line the terminal runs in the shell's place, as
    /// `ssh -t host command` does; the session ends when it does.
    pub fn command(mut self, command: Option<String>) -> Self {
        self.command = command;
        self
    }

    /// Connects, authenticates, opens a shell, and starts pumping it.
    ///
    /// Credentials are offered in order until the server is satisfied. A
    /// credential the server accepts while still wanting another is not an
    /// error — the loop simply moves on to the next one, which is exactly
    /// what "a key, then a code" needs.
    pub async fn connect(self, credentials: Vec<Credential>) -> Result<TerminalSession, DialError> {
        let size = self.size;
        let options = self.options;
        let history = self.history.clone();
        let term = self.term.clone();
        let environment = self.environment.clone();
        let command = self.command.clone();
        let connection = self.authenticate(credentials).await?;
        let window = WindowSize::new(size.columns as u32, size.rows as u32);
        let shell = connection.shell(&term, &environment, window, command.as_deref()).await?;
        Ok(TerminalSession::start_with(
            shell,
            size,
            options,
            Some(crate::Connection::Remote(connection)),
            None,
            None,
            history,
        ))
    }

    /// Authenticate once, then open independent channels on this connection.
    ///
    /// Keys are read before anything is dialled. One that cannot be used is
    /// left out — logged, never printed — and reported with the outcome if
    /// the login fails; it does not take the credentials after it down too.
    pub async fn authenticate(
        mut self,
        credentials: Vec<Credential>,
    ) -> Result<Arc<cordis_ssh::Session>, DialError> {
        if credentials.is_empty() {
            return Err(DialError::NothingToOffer);
        }
        let (offers, skipped) = prepare(credentials);
        if offers.is_empty() {
            return Err(DialError::Unusable { skipped });
        }
        let route = std::mem::take(&mut self.route);
        let connection = self.reach(route).await?;
        let session = login_prepared(connection, &self.user, offers, skipped).await?;
        Ok(Arc::new(session.environment(std::mem::take(&mut self.environment))))
    }

    /// The destination, unauthenticated, by one route.
    async fn reach(&self, route: Route) -> Result<Connection, DialError> {
        let Route { mut transport, jumps } = route;
        let mut via = None;
        for jump in jumps {
            let connection = match via.take() {
                Some(previous) => {
                    Connection::connect_through(
                        previous,
                        jump.endpoint,
                        Arc::clone(&self.verifier),
                        Arc::clone(&self.config),
                    )
                    .await?
                }
                None => self.open_first(transport.take(), jump.endpoint).await?,
            };
            via = Some(login(connection, &jump.user, jump.credentials).await?);
        }
        match via {
            Some(previous) => Ok(Connection::connect_through(
                previous,
                self.endpoint.clone(),
                Arc::clone(&self.verifier),
                Arc::clone(&self.config),
            )
            .await?),
            None => self.open_first(transport, self.endpoint.clone()).await,
        }
    }

    /// The first machine of a route: its stream opened within the reach
    /// timeout, then a handshake on it verified against `endpoint`.
    async fn open_first(
        &self,
        transport: Option<Transport>,
        endpoint: Endpoint,
    ) -> Result<Connection, DialError> {
        let transport =
            transport.unwrap_or_else(|| Transport::tcp(endpoint.host.clone(), endpoint.port));
        let stream = transport.open(self.reach_timeout).await.map_err(|error| {
            if error.is_unreachable() {
                DialError::Ssh(SshError::Unreachable {
                    endpoint: endpoint.to_string(),
                    cause: error.to_string(),
                })
            } else {
                DialError::Transport(error)
            }
        })?;
        let reached = stream.peer();
        Ok(Connection::connect_over(
            endpoint,
            stream,
            Arc::clone(&self.verifier),
            Arc::clone(&self.config),
        )
        .await?
        .reached_at(reached))
    }
}

async fn login(
    connection: Connection,
    user: &str,
    credentials: Vec<Credential>,
) -> Result<cordis_ssh::Session, DialError> {
    // Asked first, as ssh does: a server that wants nothing — Tailscale
    // SSH, a check-mode sign-in done in the browser — lets the login in
    // with no credential at all. sshd does not count this against
    // MaxAuthTries.
    let connection = match connection.offered_methods(user).await? {
        Step::Authenticated(session) => return Ok(session),
        Step::Rejected { retry, .. } | Step::AnotherFactor { next: retry, .. } => retry,
    };
    if credentials.is_empty() {
        return Err(DialError::NothingToOffer);
    }
    let (offers, skipped) = prepare(credentials);
    if offers.is_empty() {
        return Err(DialError::Unusable { skipped });
    }
    login_prepared(connection, user, offers, skipped).await
}

async fn login_prepared(
    mut connection: Connection,
    user: &str,
    offers: Vec<Offer>,
    mut skipped: Vec<SkippedKey>,
) -> Result<cordis_ssh::Session, DialError> {
    let mut refused = Vec::new();
    let mut offered = offers.into_iter().peekable();

    let session = loop {
        let Some(offer) = offered.next() else {
            // Out of credentials. Which error depends on how the last
            // attempt went, and that distinction is the difference
            // between "your password is wrong" and "now your code".
            return Err(DialError::Refused { remaining: refused, skipped });
        };

        // A key with no readable public half is unlocked before its turn,
        // while nothing about it has reached the server: a no, or three
        // wrong passphrases, leave it out and keep the connection for the
        // credentials after it — as ssh moves on to its next key.
        let offer = match offer {
            Offer::Key { position, key, unlock: Some(unlock) } if key.unlocks_first() => {
                match key.opened(unlock.as_ref()).await {
                    Ok(open) => Offer::Key { position, key: Box::new(open), unlock: None },
                    Err(problem) => {
                        tracing::warn!(position, %problem, "a private key was left out");
                        let fingerprint = key.description().fingerprint.clone();
                        skipped.push(SkippedKey { position, fingerprint, problem });
                        continue;
                    }
                }
            }
            other => other,
        };

        let step = match attempt(connection, user, &offer).await {
            Ok(step) => step,
            // A key the server accepted and that then could not be
            // unlocked ends the login — the server is waiting for its
            // signature, so the connection went with it — and is named
            // like any other.
            Err(SshError::Key(problem)) => {
                let named = match &offer {
                    Offer::Key { position, key, .. } => {
                        Some((*position, key.description().fingerprint.clone()))
                    }
                    Offer::DeviceKey { position, .. } => Some((*position, None)),
                    _ => None,
                };
                if let Some((position, fingerprint)) = named {
                    skipped.push(SkippedKey { position, fingerprint, problem });
                }
                return Err(DialError::Unusable { skipped });
            }
            Err(error) => return Err(error.into()),
        };

        match step {
            Step::Authenticated(session) => break session,
            Step::AnotherFactor { remaining, next } => {
                let remaining = names(&remaining);
                if offered.peek().is_none() {
                    return Err(DialError::MoreFactorsNeeded { remaining });
                }
                refused = remaining;
                connection = next;
            }
            Step::Rejected { remaining, retry } => {
                refused = names(&remaining);
                connection = retry;
            }
        }
    };

    Ok(session)
}

/// A credential that survived being read.
enum Offer {
    Password(String),
    Key { position: usize, key: Box<PrivateKey>, unlock: Option<Arc<dyn KeyUnlocker>> },
    DeviceKey { position: usize, key: Arc<dyn DeviceKey> },
    Interactive(Arc<dyn Prompter>),
}

/// `key` with `certificate`, or bare when the certificate will not do.
fn certified(key: PrivateKey, certificate: Option<&str>, position: usize) -> PrivateKey {
    let Some(certificate) = certificate else { return key };
    match key.with_certificate(certificate) {
        Ok(certified) => certified,
        Err(refused) => {
            let (key, problem) = *refused;
            tracing::warn!(position, %problem, "a key's certificate was left out");
            key
        }
    }
}

/// Reads every key before a connection exists, and sets aside the ones that
/// cannot be used — including a locked one with nothing to ask for its
/// passphrase, which would otherwise fail only after the server accepted it.
fn prepare(credentials: Vec<Credential>) -> (Vec<Offer>, Vec<SkippedKey>) {
    let mut offers = Vec::new();
    let mut skipped = Vec::new();
    for (position, credential) in credentials.into_iter().enumerate() {
        match credential {
            Credential::Password(password) => offers.push(Offer::Password(password)),
            Credential::Interactive(prompter) => offers.push(Offer::Interactive(prompter)),
            Credential::DeviceKey(key) => offers.push(Offer::DeviceKey { position, key }),
            Credential::PrivateKey { pem, passphrase, unlock, certificate } => {
                let read = PrivateKey::parse(&pem, passphrase.as_deref()).and_then(|key| {
                    if key.needs_passphrase() && unlock.is_none() {
                        Err(KeyError::Locked)
                    } else {
                        Ok(certified(key, certificate.as_deref(), position))
                    }
                });
                match read {
                    Ok(key) => offers.push(Offer::Key { position, key: Box::new(key), unlock }),
                    Err(problem) => {
                        tracing::warn!(position, %problem, "a private key was left out");
                        let fingerprint = PrivateKey::parse(&pem, None)
                            .ok()
                            .and_then(|key| key.description().fingerprint.clone());
                        skipped.push(SkippedKey { position, fingerprint, problem });
                    }
                }
            }
        }
    }
    (offers, skipped)
}

impl std::fmt::Debug for Dial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dial")
            .field("endpoint", &self.endpoint)
            .field("user", &self.user)
            .field("term", &self.term)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

async fn attempt(connection: Connection, user: &str, offer: &Offer) -> Result<Step, SshError> {
    match offer {
        Offer::Password(password) => connection.password(user, password).await,
        Offer::Key { key, unlock, .. } => {
            connection.private_key(user, key, unlock.as_deref()).await
        }
        Offer::DeviceKey { key, .. } => connection.device_key(user, key.as_ref()).await,
        Offer::Interactive(prompter) => {
            // A wrong code ends this round and leaves keyboard-interactive
            // available. Ask again on the same connection instead of
            // reporting the login as failed.
            let mut connection = connection;
            for _ in 0..4 {
                match connection.interactive(user, prompter.as_ref()).await? {
                    Step::Rejected { remaining, retry }
                        if remaining.iter().any(|method| method.0 == "keyboard-interactive") =>
                    {
                        connection = retry;
                    }
                    other => return Ok(other),
                }
            }
            connection.interactive(user, prompter.as_ref()).await
        }
    }
}

fn names(methods: &[cordis_ssh::Method]) -> Vec<String> {
    methods.iter().map(|method| method.0.clone()).collect()
}
