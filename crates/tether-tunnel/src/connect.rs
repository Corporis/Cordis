//! An HTTP proxy's `CONNECT`: ask for a tunnel, read one response, and hand
//! the socket back carrying nothing but the bytes that follow it.
//!
//! The response is read a byte at a time. That is slow only for a header of
//! a few hundred bytes, and it is what keeps the first bytes of the far side
//! — an SSH banner arrives unprompted — out of a buffer this module would
//! otherwise have to hand back.

use base64::Engine as _;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::TunnelError;
use crate::proxy::{ProxyServer, authority};

/// More than any proxy's response header; less than a hostile one would like.
const MAX_RESPONSE: usize = 16 * 1024;
const MAX_HEADERS: usize = 64;

/// Asks `proxy`, already connected on `stream`, for a tunnel to `host:port`.
pub(crate) async fn tunnel<S>(
    stream: &mut S,
    proxy: &ProxyServer,
    host: &str,
    port: u16,
) -> Result<(), TunnelError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let target = authority(host, port);
    let mut request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some(credentials) = &proxy.credentials {
        let token = base64::engine::general_purpose::STANDARD
            .encode(format!("{}:{}", credentials.user, credentials.password));
        request.push_str(&format!("Proxy-Authorization: Basic {token}\r\n"));
    }
    request.push_str("\r\n");

    let protocol = |cause: String| TunnelError::ProxyProtocol { proxy: proxy.describe(), cause };
    stream.write_all(request.as_bytes()).await.map_err(|error| protocol(error.to_string()))?;
    stream.flush().await.map_err(|error| protocol(error.to_string()))?;

    let header = read_header(stream).await.map_err(protocol)?;
    match status(&header).map_err(protocol)? {
        200..=299 => Ok(()),
        status => Err(TunnelError::ProxyRefused { proxy: proxy.describe(), status }),
    }
}

/// Everything up to and including the blank line, and not one byte more.
async fn read_header<S: AsyncRead + Unpin>(stream: &mut S) -> Result<Vec<u8>, String> {
    let mut header = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    loop {
        let read = stream.read(&mut byte).await.map_err(|error| error.to_string())?;
        if read == 0 {
            return Err("the proxy closed the connection".to_owned());
        }
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            return Ok(header);
        }
        if header.len() >= MAX_RESPONSE {
            return Err("the response header is too long".to_owned());
        }
    }
}

/// The status code of a complete response header.
pub(crate) fn status(header: &[u8]) -> Result<u16, String> {
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut response = httparse::Response::new(&mut headers);
    match response.parse(header) {
        Ok(httparse::Status::Complete(_)) => {
            response.code.ok_or_else(|| "no status code".to_owned())
        }
        Ok(httparse::Status::Partial) => Err("an incomplete response".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_line_is_read() {
        assert_eq!(status(b"HTTP/1.1 200 Connection established\r\n\r\n"), Ok(200));
        assert_eq!(
            status(
                b"HTTP/1.0 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic\r\n\r\n"
            ),
            Ok(407)
        );
    }

    #[test]
    fn something_that_is_not_http_is_an_error() {
        assert!(status(b"SSH-2.0-OpenSSH_9.6\r\n\r\n").is_err());
    }

    #[tokio::test]
    async fn the_bytes_after_the_response_are_left_on_the_stream() {
        let (mut client, mut server) = tokio::io::duplex(1024);
        let proxy = ProxyServer::parse("http://me:pw@proxy:3128").unwrap();
        let serve = tokio::spawn(async move {
            let mut request = vec![0u8; 512];
            let read = server.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..read]).into_owned();
            server.write_all(b"HTTP/1.1 200 OK\r\n\r\nSSH-2.0-banner\r\n").await.unwrap();
            request
        });

        tunnel(&mut client, &proxy, "fd00::7", 22).await.unwrap();
        let mut banner = [0u8; 16];
        client.read_exact(&mut banner).await.unwrap();
        assert_eq!(&banner, b"SSH-2.0-banner\r\n");

        let request = serve.await.unwrap();
        assert!(request.starts_with("CONNECT [fd00::7]:22 HTTP/1.1\r\n"), "{request}");
        assert!(request.contains("Proxy-Authorization: Basic bWU6cHc=\r\n"), "{request}");
    }

    #[tokio::test]
    async fn a_refusal_carries_its_status() {
        let (mut client, mut server) = tokio::io::duplex(1024);
        let proxy = ProxyServer::parse("proxy:3128").unwrap();
        tokio::spawn(async move {
            let mut request = vec![0u8; 512];
            let _ = server.read(&mut request).await;
            let _ = server.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n").await;
        });
        let error = tunnel(&mut client, &proxy, "box", 22).await.unwrap_err();
        assert_eq!(error, TunnelError::ProxyRefused { proxy: "proxy:3128".into(), status: 407 });
    }
}
