//! Which HTTP proxy, if any, stands between this machine and a target.
//!
//! The rules are curl's, because curl is what the person's other tools obey
//! and a host that works in a shell should work here:
//!
//! - `https_proxy` for TLS targets, `http_proxy` for plain ones, `all_proxy`
//!   for either when the specific one is absent; the lowercase name wins
//!   over the uppercase one, and uppercase `HTTP_PROXY` is not read at all
//!   (a CGI program's request headers arrive as `HTTP_*` variables).
//! - `no_proxy` is a comma-separated list. `*` alone bypasses everything. A
//!   name matches itself and every name beneath it, with or without a
//!   leading dot. An address or `address/prefix` matches by IP.
//! - A proxy without a port is on 1080.

use std::net::IpAddr;

use crate::TunnelError;

/// An HTTP proxy that understands `CONNECT`.
#[derive(Clone, PartialEq, Eq)]
pub struct ProxyServer {
    pub host: String,
    pub port: u16,
    pub credentials: Option<ProxyCredentials>,
}

/// `Proxy-Authorization: Basic`. A secret: never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct ProxyCredentials {
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for ProxyServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyServer")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("credentials", &self.credentials.is_some())
            .finish()
    }
}

impl std::fmt::Debug for ProxyCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyCredentials").finish_non_exhaustive()
    }
}

/// The default port when a proxy names none, as curl assumes.
const DEFAULT_PROXY_PORT: u16 = 1080;

impl ProxyServer {
    /// `http://[user[:password]@]host[:port]`, or `host[:port]` alone.
    ///
    /// Only `http` is spoken: a proxy reached over TLS, or a SOCKS proxy, is
    /// refused here rather than misused later.
    pub fn parse(text: &str) -> Result<Self, TunnelError> {
        let text = text.trim();
        let unusable = |reason: &str| TunnelError::Address {
            address: redact(text),
            reason: reason.to_owned(),
        };
        let with_scheme =
            if text.contains("://") { text.to_owned() } else { format!("http://{text}") };
        let url = url::Url::parse(&with_scheme).map_err(|error| unusable(&error.to_string()))?;
        if url.scheme() != "http" {
            return Err(unusable("only an http:// proxy is supported"));
        }
        let host = match url.host() {
            Some(url::Host::Ipv6(address)) => address.to_string(),
            Some(host) => host.to_string(),
            None => return Err(unusable("no host")),
        };
        let credentials = (!url.username().is_empty()).then(|| ProxyCredentials {
            user: decode(url.username()),
            password: url.password().map(decode).unwrap_or_default(),
        });
        Ok(Self { host, port: url.port().unwrap_or(DEFAULT_PROXY_PORT), credentials })
    }

    /// `host:port`, for messages. Never the credentials.
    pub fn describe(&self) -> String {
        authority(&self.host, self.port)
    }

    /// The `http://` URL [`Self::parse`] reads back as this proxy,
    /// credentials percent-encoded. A secret when it has credentials: for
    /// handing to whatever dials, never for showing.
    pub fn url(&self) -> String {
        let mut url = url::Url::parse(&format!("http://{}", authority(&self.host, self.port)))
            .expect("a host and port make a URL");
        if url.port().is_none() && self.port != 80 {
            // `url` drops a port it considers the scheme's default.
            let _ = url.set_port(Some(self.port));
        }
        if let Some(credentials) = &self.credentials {
            let _ = url.set_username(&credentials.user);
            let _ = url.set_password(Some(&credentials.password));
        }
        url.to_string().trim_end_matches('/').to_owned()
    }
}

/// The proxy settings an environment describes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProxyRules {
    pub http: Option<ProxyServer>,
    pub https: Option<ProxyServer>,
    pub all: Option<ProxyServer>,
    pub bypass: Vec<String>,
}

impl ProxyRules {
    /// Reads the process environment. A value that cannot be parsed is left
    /// out and logged — by name, never by value, since it may carry a
    /// password.
    pub fn from_environment() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// The same rules over any source of variables — a login shell's
    /// environment captured on another machine, or a test's table.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let read = |names: &[&'static str]| -> Option<(&'static str, String)> {
            for &name in names {
                if let Some(value) = lookup(name)
                    && !value.trim().is_empty()
                {
                    return Some((name, value));
                }
            }
            None
        };
        let server = |names: &[&'static str]| {
            let (name, value) = read(names)?;
            match ProxyServer::parse(&value) {
                Ok(server) => Some(server),
                Err(_) => {
                    tracing::warn!(variable = name, "a proxy variable could not be read");
                    None
                }
            }
        };
        Self {
            http: server(&["http_proxy"]),
            https: server(&["https_proxy", "HTTPS_PROXY"]),
            all: server(&["all_proxy", "ALL_PROXY"]),
            bypass: read(&["no_proxy", "NO_PROXY"])
                .map(|(_, value)| {
                    value
                        .split(',')
                        .map(|entry| entry.trim().to_owned())
                        .filter(|entry| !entry.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// The proxy to use for `host`, or `None` to go direct.
    pub fn for_target(&self, secure: bool, host: &str) -> Option<&ProxyServer> {
        if bypassed(&self.bypass, host) {
            return None;
        }
        let specific = if secure { self.https.as_ref() } else { self.http.as_ref() };
        specific.or(self.all.as_ref())
    }
}

/// Whether `host` is on the `no_proxy` list.
fn bypassed(entries: &[String], host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    let address = host.parse::<IpAddr>().ok();
    entries.iter().any(|entry| {
        if entry == "*" {
            return true;
        }
        let entry = entry.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
        if let Some(address) = address {
            return matches_address(&entry, address);
        }
        let name = entry.trim_start_matches('.');
        !name.is_empty() && (host == name || host.ends_with(&format!(".{name}")))
    })
}

/// An address entry, or a CIDR block, against an address.
fn matches_address(entry: &str, address: IpAddr) -> bool {
    let (network, prefix) = match entry.split_once('/') {
        Some((network, prefix)) => match prefix.parse::<u32>() {
            Ok(prefix) => (network, Some(prefix)),
            Err(_) => return false,
        },
        None => (entry, None),
    };
    let Ok(network) = network.parse::<IpAddr>() else { return false };
    match (network, address) {
        (IpAddr::V4(network), IpAddr::V4(address)) => {
            within(u32::from(network).into(), u32::from(address).into(), prefix.unwrap_or(32), 32)
        }
        (IpAddr::V6(network), IpAddr::V6(address)) => {
            within(u128::from(network), u128::from(address), prefix.unwrap_or(128), 128)
        }
        _ => false,
    }
}

fn within(network: u128, address: u128, prefix: u32, bits: u32) -> bool {
    if prefix > bits {
        return false;
    }
    let shift = bits - prefix;
    if shift >= 128 {
        return true;
    }
    (network >> shift) == (address >> shift)
}

/// `host:port`, bracketing an IPv6 literal.
pub(crate) fn authority(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(hex) = text.get(index + 1..index + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A proxy address for a message, with any credentials taken out.
fn redact(text: &str) -> String {
    match text.split_once('@') {
        Some((before, after)) => match before.split_once("://") {
            Some((scheme, _)) => format!("{scheme}://…@{after}"),
            None => format!("…@{after}"),
        },
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(pairs: &[(&str, &str)]) -> ProxyRules {
        let table: Vec<(String, String)> =
            pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        ProxyRules::from_lookup(|name| {
            table.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone())
        })
    }

    #[test]
    fn a_proxy_url_is_read_with_its_credentials_decoded() {
        let proxy = ProxyServer::parse("http://me%40lab:p%3Ass@proxy.lab:3128").unwrap();
        assert_eq!(proxy.host, "proxy.lab");
        assert_eq!(proxy.port, 3128);
        let credentials = proxy.credentials.unwrap();
        assert_eq!(credentials.user, "me@lab");
        assert_eq!(credentials.password, "p:ss");
    }

    #[test]
    fn a_bare_proxy_is_http_on_1080() {
        let proxy = ProxyServer::parse("proxy.lab").unwrap();
        assert_eq!((proxy.host.as_str(), proxy.port), ("proxy.lab", 1080));
        assert!(proxy.credentials.is_none());
    }

    #[test]
    fn an_ipv6_proxy_keeps_its_address() {
        let proxy = ProxyServer::parse("http://[fd00::1]:8080").unwrap();
        assert_eq!(proxy.host, "fd00::1");
        assert_eq!(proxy.describe(), "[fd00::1]:8080");
    }

    #[test]
    fn a_proxy_that_is_not_http_is_refused_and_its_password_is_not_repeated() {
        let error = ProxyServer::parse("socks5://me:secret@proxy.lab:1080").unwrap_err();
        assert!(!error.to_string().contains("secret"), "{error}");
        assert!(ProxyServer::parse("https://proxy.lab").is_err());
    }

    #[test]
    fn a_proxy_written_as_a_url_reads_back_as_itself() {
        for text in [
            "http://me%40lab:p%3Ass@proxy.lab:3128",
            "proxy.lab",
            "http://[fd00::1]:8080",
            "http://proxy.lab:80",
        ] {
            let proxy = ProxyServer::parse(text).unwrap();
            assert_eq!(
                ProxyServer::parse(&proxy.url()).unwrap(),
                proxy,
                "{text} → {}",
                proxy.url()
            );
        }
    }

    #[test]
    fn credentials_never_reach_debug_output() {
        let proxy = ProxyServer::parse("http://me:secret@proxy.lab:3128").unwrap();
        assert!(!format!("{proxy:?}").contains("secret"));
    }

    #[test]
    fn the_lowercase_variable_wins_and_uppercase_http_proxy_is_ignored() {
        let rules = rules(&[
            ("https_proxy", "http://lower:1"),
            ("HTTPS_PROXY", "http://upper:2"),
            ("HTTP_PROXY", "http://cgi:3"),
        ]);
        assert_eq!(rules.https.unwrap().host, "lower");
        assert!(rules.http.is_none());
    }

    #[test]
    fn a_secure_target_uses_https_proxy_and_falls_back_to_all_proxy() {
        let rules = rules(&[("https_proxy", "http://secure:1"), ("all_proxy", "http://any:2")]);
        assert_eq!(rules.for_target(true, "edge.example").unwrap().host, "secure");
        assert_eq!(rules.for_target(false, "edge.example").unwrap().host, "any");
    }

    #[test]
    fn no_proxy_matches_names_beneath_it_with_or_without_a_dot() {
        let rules =
            rules(&[("https_proxy", "http://p:1"), ("no_proxy", " .lab.internal, example.org ")]);
        assert!(rules.for_target(true, "box.lab.internal").is_none());
        assert!(rules.for_target(true, "lab.internal").is_none());
        assert!(rules.for_target(true, "EXAMPLE.org").is_none());
        assert!(rules.for_target(true, "deep.example.org").is_none());
        assert!(rules.for_target(true, "notexample.org").is_some());
    }

    #[test]
    fn no_proxy_matches_addresses_and_blocks() {
        let rules = rules(&[
            ("all_proxy", "http://p:1"),
            ("no_proxy", "10.0.0.0/8,192.168.1.7,::1,fd00::/16"),
        ]);
        assert!(rules.for_target(true, "10.20.30.40").is_none());
        assert!(rules.for_target(true, "192.168.1.7").is_none());
        assert!(rules.for_target(true, "192.168.1.8").is_some());
        assert!(rules.for_target(true, "[::1]").is_none());
        assert!(rules.for_target(true, "fd00:1::2").is_none());
        assert!(rules.for_target(true, "fe80::1").is_some());
    }

    #[test]
    fn a_star_bypasses_everything() {
        let rules = rules(&[("all_proxy", "http://p:1"), ("NO_PROXY", "*")]);
        assert!(rules.for_target(true, "anything.example").is_none());
    }

    #[test]
    fn an_unreadable_variable_is_left_out() {
        let rules = rules(&[("https_proxy", "socks5://p:1")]);
        assert!(rules.https.is_none());
    }
}
