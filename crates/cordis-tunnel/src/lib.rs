//! Byte streams that are not a plain socket.
//!
//! An SSH handshake needs only something that reads and writes bytes
//! (`cordis_ssh::Connection::connect_over`). Most of the time that is a TCP
//! socket. Sometimes the only way out of a network is an HTTP proxy's
//! `CONNECT`, and sometimes the far machine is reachable only as a WebSocket
//! behind an edge that terminates TLS and forwards the bytes inside to its
//! SSH port. This crate opens those, and hands back one [`Stream`].
//!
//! ```text
//! Transport ──open(timeout)──▶ [TCP] ──CONNECT?──▶ [TLS ─▶ WebSocket]? ──▶ Stream
//! ```
//!
//! It knows nothing about SSH, and nothing about which service runs the edge:
//! the headers a WebSocket carries are the caller's (spec §3, §6). It reads
//! no files. [`ProxyRules::from_environment`] reads the environment only
//! when a caller asks it to.
//!
//! `tungstenite`, `rustls` and `httparse` types stop here (spec §8).

mod connect;
mod error;
mod proxy;
mod tls;
mod transport;
mod websocket;

pub use error::TunnelError;
pub use proxy::{ProxyCredentials, ProxyRules, ProxyServer};
pub use transport::{Header, Stream, Transport};
