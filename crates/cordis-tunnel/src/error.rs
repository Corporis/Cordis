//! What can go wrong opening a stream, in this crate's own words.
//!
//! No `tungstenite`, `rustls` or `io::Error` type appears in a variant: their
//! text is diagnostic context, never the API (spec §18).

/// A failure opening a [`Transport`](crate::Transport).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TunnelError {
    /// The address itself cannot be used — a scheme this crate does not
    /// speak, a URL with no host, a plain `ws://` to a machine that is not
    /// this one. Nothing was dialled.
    #[error("{address} cannot be used: {reason}")]
    Address { address: String, reason: String },

    /// No socket: refused, no route, no such name.
    #[error("could not reach {target}: {cause}")]
    Connect { target: String, cause: String },

    /// The proxy answered `CONNECT` with something other than success.
    /// `407` is a proxy that wants credentials.
    #[error("the proxy {proxy} refused with HTTP {status}")]
    ProxyRefused { proxy: String, status: u16 },

    /// The proxy said something that is not an HTTP response.
    #[error("the proxy {proxy} did not answer as a proxy: {cause}")]
    ProxyProtocol { proxy: String, cause: String },

    /// TLS failed — including a certificate the system does not trust.
    #[error("TLS with {host} failed: {cause}")]
    Tls { host: String, cause: String },

    /// The server answered the upgrade with an HTTP status instead of a
    /// WebSocket. A redirect or `401`/`403` is a server that wants the
    /// person to sign in first ([`Self::needs_authorization`]).
    #[error("{host} refused the connection with HTTP {status}")]
    Refused { host: String, status: u16, location: Option<String> },

    /// The upgrade went wrong in some other way.
    #[error("{host} did not answer as a WebSocket: {cause}")]
    Upgrade { host: String, cause: String },

    /// Nothing usable came back in time.
    #[error("{target} did not answer within {seconds}s")]
    TimedOut { target: String, seconds: u64 },
}

impl TunnelError {
    /// Whether the far side is asking for a sign-in rather than being
    /// unreachable. A redirect is how an access gateway sends a client that
    /// carries no token to its login page.
    pub fn needs_authorization(&self) -> bool {
        matches!(self, Self::Refused { status, .. } if *status == 401 || *status == 403 || (300..400).contains(status))
    }

    /// Whether another way to the same machine is worth trying. A sign-in
    /// the person has to give, or an address that can never work, is not
    /// solved by trying elsewhere: it is reported.
    pub fn is_unreachable(&self) -> bool {
        !self.needs_authorization() && !matches!(self, Self::Address { .. })
    }
}
