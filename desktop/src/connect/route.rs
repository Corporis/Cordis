//! The ways to a host: its address, its jump hosts, its tunnel.

use cordis_core::tunnel::{ProxyServer, Transport};
use cordis_core::{CordisError, Jump, Route};
use cordis_desktop_core::hosts::{ConnectionMethod, Host};

use crate::platform::secrets;

/// Build only the selected route. SSH routes never consult tunnel credentials or proxy settings.
pub(super) fn route(host: &Host, through: Vec<Jump>) -> Result<Route, CordisError> {
    if let Some(cause) = host.route_problem() {
        return Err(CordisError::RouteUnusable { cause });
    }
    match host.method {
        Some(ConnectionMethod::Direct) => Ok(Route::direct()),
        Some(ConnectionMethod::JumpHosts) if through.len() == host.jumps.len() => {
            Ok(Route::through(through))
        }
        Some(ConnectionMethod::JumpHosts) => Err(CordisError::RouteUnusable {
            cause: "The configured jump chain is incomplete.".into(),
        }),
        Some(ConnectionMethod::Tunnel) => {
            let hostname = host.tunnel.as_deref().expect("validated tunnel hostname");
            websocket(hostname, tunnel_proxy(hostname), access_headers(host))
        }
        None => unreachable!("validated connection method"),
    }
}

/// The tunnel's WebSocket to `hostname`, its headers, and its proxy; a
/// proxy left blank is none.
fn websocket(
    hostname: &str,
    proxy: Option<String>,
    headers: Vec<(String, String)>,
) -> Result<Route, CordisError> {
    let mut transport = Transport::websocket(&format!("https://{hostname}"))?;
    for (name, value) in headers {
        transport = transport.header(name, value)?;
    }
    let proxy = proxy
        .filter(|text| !text.trim().is_empty())
        .map(|text| ProxyServer::parse(&text))
        .transpose()?;
    Ok(Route::over(transport.proxy(proxy)))
}

/// What the tunnel's WebSocket carries through Cloudflare Access: this
/// device's service token for the tunnel's account, else the token a
/// browser sign-in left for that hostname (Decisions/0026). Nothing kept
/// is nothing sent, and Access asks for a sign-in.
fn access_headers(host: &Host) -> Vec<(String, String)> {
    use cordis_desktop_core::cloudflare::access;
    let Some(hostname) = host.tunnel.as_deref() else { return Vec::new() };
    let read = |item: &str| secrets::read(secrets::CREDENTIALS, item).ok().flatten();
    let devices = read(access::DEVICE_ITEM).map(|text| access::parse_devices(&text));
    let app_token = read(&access::app_token_item(hostname));
    access::headers(
        host.tunnel_account.as_deref(),
        &devices.unwrap_or_default(),
        app_token.as_deref(),
        chrono::Utc::now().timestamp(),
    )
}

/// The proxy Settings ▸ Network gives a tunnel to `hostname`, as the URL
/// the SDK reads. A manual address that is not one is handed on as typed,
/// for the SDK to refuse by name — never quietly taken for direct.
pub(crate) fn tunnel_proxy(hostname: &str) -> Option<String> {
    use cordis_desktop_core::network::{Network, Proxy, system_rules};
    let network = Network::load();
    let environment = cordis_tunnel::ProxyRules::from_environment();
    match network.proxy_for(hostname, &environment, &system_rules) {
        Ok(proxy) => proxy.map(|(server, _)| server.url()),
        Err(_) => match network.proxy {
            Proxy::Manual(address) => Some(address),
            _ => None,
        },
    }
}

/// The selected route shown on a connected terminal.
pub(crate) fn route_label(host: &Host, hosts: &[Host]) -> Option<String> {
    match host.method? {
        ConnectionMethod::Direct => None,
        ConnectionMethod::JumpHosts => {
            let names: Vec<_> = host
                .jumps
                .iter()
                .map(|id| {
                    hosts
                        .iter()
                        .find(|hop| &hop.id == id)
                        .map_or_else(|| id.clone(), Host::display_name)
                })
                .collect();
            Some(format!("Through {}", names.join(" → ")))
        }
        ConnectionMethod::Tunnel => {
            host.tunnel.as_ref().map(|name| format!("Through tunnel {name}"))
        }
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;

    #[test]
    fn profile_selection_controls_the_only_route() {
        let mut host = Host {
            jumps: vec!["bastion".into()],
            tunnel: Some("box.example".into()),
            ..Host::local()
        };
        assert!(route(&host, vec![]).unwrap().transport.is_none());
        assert_eq!(route_label(&host, &[]), None);
        host.method = Some(ConnectionMethod::JumpHosts);
        let hop = Jump {
            endpoint: cordis_core::ssh::Endpoint::new("bastion", 22),
            user: "ada".into(),
            credentials: vec![],
        };
        let selected = route(&host, vec![hop]).unwrap();
        assert_eq!(selected.jumps.len(), 1);
        assert!(selected.transport.is_none());
        assert_eq!(route_label(&host, &[]).as_deref(), Some("Through bastion"));
        host.method = Some(ConnectionMethod::Tunnel);
        assert_eq!(route_label(&host, &[]).as_deref(), Some("Through tunnel box.example"));
        host.tunnel = None;
        assert!(route(&host, vec![]).is_err());
        host.method = None;
        assert!(route(&host, vec![]).is_err());
    }
}
