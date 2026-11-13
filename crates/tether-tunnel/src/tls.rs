//! TLS to a WebSocket server, verified against the operating system's trust
//! store. There is no option to skip verification, and there will not be
//! one (spec §18).

use std::sync::{Arc, OnceLock};

use rustls::pki_types::ServerName;
use rustls_platform_verifier::BuilderVerifierExt as _;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::TunnelError;

fn provider() -> rustls::crypto::CryptoProvider {
    #[cfg(windows)]
    {
        rustls::crypto::ring::default_provider()
    }
    #[cfg(not(windows))]
    {
        rustls::crypto::aws_lc_rs::default_provider()
    }
}

/// Built once: reading the system's roots is not free, and nothing in it
/// varies per connection.
fn config() -> Result<Arc<rustls::ClientConfig>, String> {
    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(provider()))
                .with_safe_default_protocol_versions()
                .map_err(|error| error.to_string())?
                .with_platform_verifier()
                .map_err(|error| error.to_string())?
                .with_no_client_auth();
            // A WebSocket upgrade is HTTP/1.1; an edge that would otherwise
            // pick h2 must not.
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            Ok(Arc::new(config))
        })
        .clone()
}

pub(crate) async fn wrap<S>(stream: S, host: &str) -> Result<TlsStream<S>, TunnelError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let failed = |cause: String| TunnelError::Tls { host: host.to_owned(), cause };
    let config = config().map_err(failed)?;
    let name = ServerName::try_from(host.to_owned()).map_err(|error| failed(error.to_string()))?;
    TlsConnector::from(config)
        .connect(name, stream)
        .await
        .map_err(|error| failed(error.to_string()))
}
