//! This machine as a host: another device's SSH client reaches a terminal
//! that is already open here. What it serves is the caller's business — each
//! shell a client asks for is handed over as a [`Served`]: what the client
//! types and how big it is, and a way back to it. `russh` types stop here.
//!
//! Only keys log in: no password, no keyboard-interactive. The keys are the
//! caller's to name ([`Server::authorize`]) and can change while it listens.
//! A shell is all a client gets; a command, a subsystem or a forwarded port
//! is refused.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};

use russh::keys::{Algorithm, HashAlg, PrivateKey, PublicKey};
use russh::server::{Auth, Handle, Handler, Msg, PublicKeyOffer, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, MethodKind, MethodSet, Pty};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::{KeyError, SshError, WindowSize};

/// The key this machine proves itself with, kept by the caller between runs
/// so a client that trusted it once still does.
pub struct HostIdentity {
    key: PrivateKey,
}

impl HostIdentity {
    /// A new Ed25519 key from the operating system's randomness.
    pub fn generate() -> Result<Self, KeyError> {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)
            .map_err(|error| KeyError::Unreadable { cause: error.to_string() })?;
        Ok(Self { key })
    }

    /// The Ed25519 key a 32-byte seed makes (RFC 8032): one kept elsewhere
    /// as raw bytes — a device's own signing key — read as an SSH key.
    pub fn ed25519(seed: &[u8; 32]) -> Self {
        let pair = russh::keys::ssh_key::private::Ed25519Keypair::from_seed(seed);
        Self { key: PrivateKey::from(pair) }
    }

    /// One written by [`HostIdentity::to_openssh`].
    pub fn parse(text: &str) -> Result<Self, KeyError> {
        let key = PrivateKey::from_openssh(text)
            .map_err(|error| KeyError::Unreadable { cause: error.to_string() })?;
        Ok(Self { key })
    }

    /// The private key in OpenSSH's format, for the caller to keep where only
    /// this user can read it.
    pub fn to_openssh(&self) -> Result<String, KeyError> {
        let text = self
            .key
            .to_openssh(Default::default())
            .map_err(|error| KeyError::Unreadable { cause: error.to_string() })?;
        Ok(text.to_string())
    }

    /// The public half as an OpenSSH line, for a `known_hosts` entry or an
    /// `authorized_keys` one.
    pub fn public_key(&self) -> String {
        self.key.public_key().to_openssh().unwrap_or_default()
    }

    /// What a client is shown when it first meets this machine.
    pub fn fingerprint(&self) -> String {
        self.key.public_key().fingerprint(HashAlg::Sha256).to_string()
    }
}

impl std::fmt::Debug for HostIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostIdentity").field("fingerprint", &self.fingerprint()).finish()
    }
}

/// A shell a client asked for, handed to the caller to connect to something.
pub struct Served {
    /// Whom the client logged in as.
    pub user: String,
    /// What it named its terminal (`TERM`).
    pub term: String,
    /// How big its window is.
    pub size: WindowSize,
    /// What it types, its resizes, and its going.
    pub from_client: UnboundedReceiver<FromClient>,
    /// The way back.
    pub to_client: ToClient,
}

impl std::fmt::Debug for Served {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Served").field("user", &self.user).field("size", &self.size).finish()
    }
}

/// What a client sends a served shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromClient {
    Typed(Vec<u8>),
    Resized(WindowSize),
    /// The channel closed or the client went: nothing more comes.
    Gone,
}

/// Bytes back to one client's shell.
#[derive(Clone)]
pub struct ToClient {
    handle: Handle,
    channel: ChannelId,
}

impl ToClient {
    /// Sends what the served terminal printed.
    pub async fn send(&self, bytes: Vec<u8>) -> Result<(), SshError> {
        self.handle
            .data(self.channel, bytes)
            .await
            .map_err(|_| SshError::Disconnected { cause: "the client went".into() })
    }

    /// Ends the shell, as a program exiting with `status` would.
    pub async fn end(&self, status: u32) {
        let _ = self.handle.exit_status_request(self.channel, status).await;
        let _ = self.handle.eof(self.channel).await;
        let _ = self.handle.close(self.channel).await;
    }
}

/// Listening for clients until dropped.
pub struct Server {
    address: SocketAddr,
    authorized: Arc<RwLock<Vec<PublicKey>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Server {
    /// Listens at `address` as `identity`, letting in the `authorized`
    /// public keys (OpenSSH lines), and hands each shell asked for to
    /// `served`.
    pub async fn listen(
        address: SocketAddr,
        identity: HostIdentity,
        authorized: &[String],
        served: UnboundedSender<Served>,
    ) -> Result<Self, SshError> {
        let cannot = |cause: std::io::Error| SshError::CannotListen {
            address: address.to_string(),
            cause: cause.to_string(),
        };
        let listener = tokio::net::TcpListener::bind(address).await.map_err(cannot)?;
        let address = listener.local_addr().map_err(cannot)?;
        let authorized = Arc::new(RwLock::new(parse_keys(authorized)));
        let config = Arc::new(russh::server::Config {
            methods: MethodSet::from(&[MethodKind::PublicKey][..]),
            keys: vec![identity.key],
            auth_rejection_time: std::time::Duration::from_millis(300),
            auth_rejection_time_initial: Some(std::time::Duration::ZERO),
            ..Default::default()
        });
        let keys = Arc::clone(&authorized);
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let _ = socket.set_nodelay(true);
                let client = Client::new(Arc::clone(&keys), served.clone());
                let config = Arc::clone(&config);
                tokio::spawn(async move {
                    if let Ok(session) = russh::server::run_stream(config, socket, client).await {
                        let _ = session.await;
                    }
                });
            }
        });
        Ok(Self { address, authorized, task })
    }

    /// Where it listens: the port the system chose, when asked for zero.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Lets in these keys from now on, and no others.
    pub fn authorize(&self, authorized: &[String]) {
        let keys = parse_keys(authorized);
        if let Ok(mut held) = self.authorized.write() {
            *held = keys;
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server").field("address", &self.address).finish()
    }
}

/// The lines that parse; one that does not lets nobody in.
fn parse_keys(lines: &[String]) -> Vec<PublicKey> {
    lines.iter().filter_map(|line| PublicKey::from_openssh(line.trim()).ok()).collect()
}

/// A channel's terminal, as asked for before its shell.
#[derive(Default)]
struct Asked {
    term: String,
    size: WindowSize,
}

/// One client's connection.
struct Client {
    authorized: Arc<RwLock<Vec<PublicKey>>>,
    served: UnboundedSender<Served>,
    user: String,
    asked: HashMap<ChannelId, Asked>,
    open: HashMap<ChannelId, UnboundedSender<FromClient>>,
}

impl Client {
    fn new(authorized: Arc<RwLock<Vec<PublicKey>>>, served: UnboundedSender<Served>) -> Self {
        Self {
            authorized,
            served,
            user: String::new(),
            asked: HashMap::new(),
            open: HashMap::new(),
        }
    }

    fn lets_in(&self, offered: &PublicKey) -> bool {
        self.authorized
            .read()
            .is_ok_and(|keys| keys.iter().any(|key| key.key_data() == offered.key_data()))
    }

    fn tell(&mut self, channel: ChannelId, message: FromClient) {
        let gone = message == FromClient::Gone;
        if let Some(sender) = self.open.get(&channel) {
            let _ = sender.send(message);
        }
        if gone {
            self.open.remove(&channel);
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        for (_, sender) in self.open.drain() {
            let _ = sender.send(FromClient::Gone);
        }
    }
}

fn refused() -> Auth {
    Auth::Reject { proceed_with_methods: None, partial_success: false }
}

impl Handler for Client {
    type Error = russh::Error;

    async fn auth_publickey_offered(
        &mut self,
        _: &str,
        offered: PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        Ok(if self.lets_in(offered.public_key) { Auth::Accept } else { refused() })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        offered: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        if !self.lets_in(offered.public_key) {
            return Ok(refused());
        }
        self.user = user.to_owned();
        Ok(Auth::Accept)
    }

    async fn auth_password(&mut self, _: &str, _: &str) -> Result<Auth, Self::Error> {
        Ok(refused())
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        open: russh::server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.asked.insert(channel.id(), Asked::default());
        open.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        columns: u32,
        rows: u32,
        width: u32,
        height: u32,
        _: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let asked = self.asked.entry(channel).or_default();
        asked.term = term.to_owned();
        asked.size = WindowSize { columns, rows, pixels: [width, height] };
        session.channel_success(channel)?;
        Ok(())
    }

    async fn env_request(
        &mut self,
        channel: ChannelId,
        _: &str,
        _: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)?;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let asked = self.asked.remove(&channel).unwrap_or_default();
        let (sender, from_client) = unbounded_channel();
        let served = Served {
            user: self.user.clone(),
            term: asked.term,
            size: asked.size,
            from_client,
            to_client: ToClient { handle: session.handle(), channel },
        };
        if self.served.send(served).is_err() {
            session.channel_failure(channel)?;
            return Ok(());
        }
        self.open.insert(channel, sender);
        session.channel_success(channel)?;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        _: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)?;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        _: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(channel)?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.tell(channel, FromClient::Typed(data.to_vec()));
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        columns: u32,
        rows: u32,
        width: u32,
        height: u32,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        let size = WindowSize { columns, rows, pixels: [width, height] };
        self.tell(channel, FromClient::Resized(size));
        Ok(())
    }

    async fn channel_eof(
        &mut self,
        channel: ChannelId,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.tell(channel, FromClient::Gone);
        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.tell(channel, FromClient::Gone);
        Ok(())
    }
}
