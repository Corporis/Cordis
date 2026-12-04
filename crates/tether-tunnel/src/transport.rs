//! What to open, and the stream it becomes.

use std::net::IpAddr;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::proxy::{ProxyServer, authority};
use crate::websocket::ByteStream;
use crate::{TunnelError, connect, tls};

/// The largest message accepted from the far side. Far more than an SSH
/// packet; far less than would let a peer make this side allocate at will.
const MAX_INBOUND: usize = 1024 * 1024;

/// One header an upgrade request carries. Its value is often a token, so it
/// is never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    pub value: String,
}

impl std::fmt::Debug for Header {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Header").field("name", &self.name).finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Target {
    Tcp { host: String, port: u16 },
    WebSocket { url: url::Url, host: String, port: u16, secure: bool, headers: Vec<Header> },
}

/// A way to reach one machine's byte stream.
///
/// ```no_run
/// # async fn example() -> Result<(), tether_tunnel::TunnelError> {
/// use std::time::Duration;
/// use tether_tunnel::{ProxyRules, Transport};
///
/// let rules = ProxyRules::from_environment();
/// let stream = Transport::websocket("https://box.example.org")?
///     .proxy(rules.for_target(true, "box.example.org").cloned())
///     .open(Duration::from_secs(20))
///     .await?;
/// # drop(stream); Ok(()) }
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct Transport {
    target: Target,
    proxy: Option<ProxyServer>,
}

impl std::fmt::Debug for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.describe())
    }
}

impl Transport {
    /// A TCP connection to `host:port`.
    pub fn tcp(host: impl Into<String>, port: u16) -> Self {
        Self { target: Target::Tcp { host: host.into(), port }, proxy: None }
    }

    /// A WebSocket whose binary messages carry the stream.
    ///
    /// `https://` and `wss://` are the same thing here, as are `http://` and
    /// `ws://`. Plain `ws://` is accepted only to this machine: anything a
    /// caller adds as a header — a sign-in token — would otherwise cross a
    /// network in the clear.
    pub fn websocket(address: &str) -> Result<Self, TunnelError> {
        let unusable = |reason: &str| TunnelError::Address {
            address: address.to_owned(),
            reason: reason.to_owned(),
        };
        let mut url = url::Url::parse(address).map_err(|error| unusable(&error.to_string()))?;
        let secure = match url.scheme() {
            "https" | "wss" => true,
            "http" | "ws" => false,
            _ => return Err(unusable("the scheme must be https, wss, http or ws")),
        };
        url.set_scheme(if secure { "wss" } else { "ws" })
            .map_err(|()| unusable("the scheme cannot be changed"))?;
        let host = match url.host() {
            Some(url::Host::Ipv6(address)) => address.to_string(),
            Some(host) => host.to_string(),
            None => return Err(unusable("no host")),
        };
        if !secure && !is_loopback(&host) {
            return Err(unusable("an unencrypted WebSocket may only reach this machine"));
        }
        let port = url.port_or_known_default().unwrap_or(if secure { 443 } else { 80 });
        if !url.username().is_empty() || url.password().is_some() {
            return Err(unusable("credentials belong in a header, not the address"));
        }
        Ok(Self {
            target: Target::WebSocket { url, host, port, secure, headers: Vec::new() },
            proxy: None,
        })
    }

    /// Adds a header to the upgrade request. Refused for a TCP transport,
    /// which has no request, and for a name or value HTTP cannot carry.
    pub fn header(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<Self, TunnelError> {
        let (name, value) = (name.into(), value.into());
        let description = self.describe();
        let Target::WebSocket { headers, .. } = &mut self.target else {
            return Err(TunnelError::Address {
                address: description,
                reason: "a TCP connection carries no headers".to_owned(),
            });
        };
        if HeaderName::from_bytes(name.as_bytes()).is_err()
            || HeaderValue::from_str(&value).is_err()
        {
            return Err(TunnelError::Address {
                address: description,
                reason: format!("{name} is not a header HTTP can carry"),
            });
        }
        headers.push(Header { name, value });
        Ok(self)
    }

    /// Goes through an HTTP proxy's `CONNECT`, or direct with `None`.
    pub fn proxy(mut self, proxy: Option<ProxyServer>) -> Self {
        self.proxy = proxy;
        self
    }

    /// The host this transport reaches.
    pub fn host(&self) -> &str {
        match &self.target {
            Target::Tcp { host, .. } | Target::WebSocket { host, .. } => host,
        }
    }

    /// Whether this is a TLS WebSocket.
    pub fn is_secure(&self) -> bool {
        matches!(self.target, Target::WebSocket { secure: true, .. })
    }

    /// Where this goes, for a person or a log: no header and no password.
    pub fn describe(&self) -> String {
        let target = match &self.target {
            Target::Tcp { host, port } => authority(host, *port),
            Target::WebSocket { url, .. } => {
                let mut shown = url.clone();
                shown.set_query(None);
                shown.set_fragment(None);
                shown.to_string().trim_end_matches('/').to_owned()
            }
        };
        match &self.proxy {
            Some(proxy) => format!("{target} via {}", proxy.describe()),
            None => target,
        }
    }

    /// Opens the stream, giving up after `timeout`.
    ///
    /// The whole of it — the socket, the proxy, TLS and the upgrade — is
    /// bounded, because a route that never answers must not keep a person
    /// from the one that would.
    pub async fn open(&self, timeout: Duration) -> Result<Stream, TunnelError> {
        match tokio::time::timeout(timeout, self.open_now()).await {
            Ok(result) => result,
            Err(_) => {
                Err(TunnelError::TimedOut { target: self.describe(), seconds: timeout.as_secs() })
            }
        }
    }

    async fn open_now(&self) -> Result<Stream, TunnelError> {
        let (host, port) = match &self.target {
            Target::Tcp { host, port } | Target::WebSocket { host, port, .. } => (host, *port),
        };
        let socket = match &self.proxy {
            Some(proxy) => {
                let mut socket = dial(&proxy.host, proxy.port).await?;
                connect::tunnel(&mut socket, proxy, host, port).await?;
                socket
            }
            None => dial(host, port).await?,
        };
        match &self.target {
            // Only a socket that goes straight there knows the far end.
            Target::Tcp { .. } if self.proxy.is_none() => {
                let peer = socket.peer_addr().ok().map(|address| address.ip());
                Ok(Stream { peer, ..Stream::new(socket) })
            }
            Target::Tcp { .. } => Ok(Stream::new(socket)),
            Target::WebSocket { url, headers, secure: true, .. } => {
                let tls = tls::wrap(socket, host).await?;
                upgrade(tls, url, headers, host).await
            }
            Target::WebSocket { url, headers, secure: false, .. } => {
                upgrade(socket, url, headers, host).await
            }
        }
    }
}

async fn dial(host: &str, port: u16) -> Result<TcpStream, TunnelError> {
    let socket = TcpStream::connect((host, port)).await.map_err(|error| TunnelError::Connect {
        target: authority(host, port),
        cause: error.to_string(),
    })?;
    // Keystrokes are small writes; Nagle would hold each one back.
    if let Err(error) = socket.set_nodelay(true) {
        tracing::debug!(%error, "TCP_NODELAY could not be set");
    }
    Ok(socket)
}

async fn upgrade<S>(
    stream: S,
    url: &url::Url,
    headers: &[Header],
    host: &str,
) -> Result<Stream, TunnelError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let failed = |cause: String| TunnelError::Upgrade { host: host.to_owned(), cause };
    let mut request =
        url.as_str().into_client_request().map_err(|error| failed(error.to_string()))?;
    for header in headers {
        // Both were checked when the header was added.
        let name = HeaderName::from_bytes(header.name.as_bytes())
            .map_err(|error| failed(error.to_string()))?;
        let value =
            HeaderValue::from_str(&header.value).map_err(|error| failed(error.to_string()))?;
        request.headers_mut().append(name, value);
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_INBOUND))
        .max_frame_size(Some(MAX_INBOUND));
    match tokio_tungstenite::client_async_with_config(request, stream, Some(config)).await {
        Ok((socket, _)) => Ok(Stream::new(ByteStream::new(socket))),
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => Err(TunnelError::Refused {
            host: host.to_owned(),
            status: response.status().as_u16(),
            location: response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
        }),
        Err(error) => Err(failed(error.to_string())),
    }
}

fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
}

trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

/// An open byte stream. What carries it — a socket, a proxy's tunnel, TLS,
/// a WebSocket — is not visible from here, and does not need to be.
pub struct Stream {
    inner: Box<dyn Io>,
    peer: Option<IpAddr>,
}

impl Stream {
    fn new(inner: impl AsyncRead + AsyncWrite + Send + Unpin + 'static) -> Self {
        Self { inner: Box::new(inner), peer: None }
    }

    /// The address a direct TCP connection reached: which of a name's
    /// addresses answered. `None` through a proxy or a WebSocket, where the
    /// socket ends elsewhere.
    pub fn peer(&self) -> Option<IpAddr> {
        self.peer
    }
}

impl std::fmt::Debug for Stream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Stream")
    }
}

impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut *self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut *self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut *self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut *self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_becomes_a_secure_websocket_on_443() {
        let transport = Transport::websocket("https://box.example.org").unwrap();
        assert!(transport.is_secure());
        assert_eq!(transport.host(), "box.example.org");
        assert_eq!(transport.describe(), "wss://box.example.org");
    }

    #[test]
    fn plain_websockets_may_only_reach_this_machine() {
        assert!(Transport::websocket("ws://127.0.0.1:9000").is_ok());
        assert!(Transport::websocket("http://localhost:9000").is_ok());
        assert!(Transport::websocket("ws://[::1]:9000").is_ok());
        let error = Transport::websocket("ws://box.example.org").unwrap_err();
        assert!(!error.is_unreachable(), "an address problem is not worth retrying elsewhere");
    }

    #[test]
    fn other_schemes_and_credentials_in_the_address_are_refused() {
        assert!(Transport::websocket("ftp://box.example.org").is_err());
        assert!(Transport::websocket("https://user:pw@box.example.org").is_err());
    }

    #[test]
    fn header_values_are_never_described() {
        let transport = Transport::websocket("https://box.example.org/?q=secret")
            .unwrap()
            .header("x-token", "secret")
            .unwrap()
            .proxy(Some(ProxyServer::parse("http://me:secret@proxy:3128").unwrap()));
        let shown = format!("{transport:?} {}", transport.describe());
        assert!(!shown.contains("secret"), "{shown}");
        assert!(shown.contains("via proxy:3128"), "{shown}");
    }

    #[test]
    fn a_header_http_cannot_carry_is_refused() {
        let transport = Transport::websocket("https://box.example.org").unwrap();
        assert!(transport.clone().header("bad name", "v").is_err());
        assert!(transport.header("x-token", "line\nbreak").is_err());
        assert!(Transport::tcp("box", 22).header("x-token", "v").is_err());
    }

    #[test]
    fn authorization_problems_are_told_apart_from_unreachability() {
        let refused = |status| TunnelError::Refused { host: "h".into(), status, location: None };
        assert!(refused(302).needs_authorization());
        assert!(refused(403).needs_authorization());
        assert!(!refused(502).needs_authorization());
        assert!(refused(502).is_unreachable());
        assert!(TunnelError::TimedOut { target: "t".into(), seconds: 1 }.is_unreachable());
    }
}
