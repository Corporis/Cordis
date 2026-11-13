//! The Cloudflare API calls a tunnel needs, and nothing else (Decisions/0025).
//!
//! Every call goes through a [`Transport`]: the system's curl here, with the
//! token and any proxy handed over on its standard input so neither is in
//! the process list; a table of answers in tests.

use serde_json::{Value, json};

pub(super) const BASE: &str = "https://api.cloudflare.com/client/v4";
/// The name every tunnel Tether makes starts with, so its own can be told
/// from a person's others.
pub const TUNNEL_PREFIX: &str = "tether-";
/// Where a tunnel's hostname sends its traffic on the far machine.
const SSH_SERVICE: &str = "ssh://localhost:22";

/// One request, and its answer: the HTTP status and the JSON body.
pub trait Transport: Send + Sync {
    fn send(
        &self,
        method: &str,
        url: &str,
        token: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), String>;
}

/// What went wrong talking to Cloudflare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    /// No answer: no network, no curl, a proxy that refused.
    Transport(String),
    /// Cloudflare said no, and why — `errors[].message`, joined.
    Refused { status: u16, message: String },
    /// An answer this client does not understand.
    Unexpected(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(cause) => write!(f, "Cloudflare could not be reached: {cause}"),
            Self::Refused { status: 401 | 403, message } => {
                write!(f, "The API token was not accepted: {message}")
            }
            Self::Refused { message, .. } => write!(f, "Cloudflare refused: {message}"),
            Self::Unexpected(what) => write!(f, "Cloudflare answered unexpectedly: {what}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone {
    pub id: String,
    pub name: String,
    pub account: String,
}

/// A tunnel just made, and the token its connector runs with — a secret.
#[derive(Clone, PartialEq, Eq)]
pub struct Created {
    pub id: String,
    pub token: String,
}

impl std::fmt::Debug for Created {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Created").field("id", &self.id).finish_non_exhaustive()
    }
}

/// What Cloudflare says of a tunnel's connectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    /// Connected to the edge.
    Healthy,
    /// Some connections, not all.
    Degraded,
    /// Made, and never connected.
    Inactive,
    /// Was connected, is not.
    Down,
}

pub struct Client<'a> {
    token: String,
    transport: &'a dyn Transport,
}

impl std::fmt::Debug for Client<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").finish_non_exhaustive()
    }
}

impl<'a> Client<'a> {
    pub fn new(token: impl Into<String>, transport: &'a dyn Transport) -> Self {
        Self { token: token.into(), transport }
    }

    /// The envelope's `result`, or why there is none.
    pub(super) fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, ApiError> {
        let url = format!("{BASE}{path}");
        let (status, answer) = self
            .transport
            .send(method, &url, &self.token, body.as_ref())
            .map_err(ApiError::Transport)?;
        if answer["success"].as_bool() == Some(true) && (200..300).contains(&status) {
            return Ok(answer["result"].clone());
        }
        let messages: Vec<String> = answer["errors"]
            .as_array()
            .map(|errors| {
                errors.iter().filter_map(|e| e["message"].as_str().map(str::to_owned)).collect()
            })
            .unwrap_or_default();
        let message =
            if messages.is_empty() { format!("HTTP {status}") } else { messages.join("; ") };
        Err(ApiError::Refused { status, message })
    }

    /// That the token is one Cloudflare knows, and is active.
    pub fn verify(&self) -> Result<(), ApiError> {
        let result = self.call("GET", "/user/tokens/verify", None)?;
        match result["status"].as_str() {
            Some("active") => Ok(()),
            other => Err(ApiError::Refused {
                status: 403,
                message: format!("the token is {}", other.unwrap_or("not active")),
            }),
        }
    }

    /// The zone `hostname` is in: the longest of its suffixes the token can
    /// see. `box.lab.example.org` is in `lab.example.org` if that is a zone,
    /// else in `example.org`.
    pub fn zone_for(&self, hostname: &str) -> Result<Zone, ApiError> {
        let labels: Vec<&str> = hostname.trim_end_matches('.').split('.').collect();
        for start in 0..labels.len().saturating_sub(1) {
            let candidate = labels[start..].join(".");
            let found = self.call("GET", &format!("/zones?name={candidate}"), None)?;
            if let Some(zone) = found.as_array().and_then(|zones| zones.first()) {
                let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
                return Ok(Zone {
                    id: text(&zone["id"]),
                    name: text(&zone["name"]),
                    account: text(&zone["account"]["id"]),
                });
            }
        }
        Err(ApiError::Refused {
            status: 404,
            message: format!("no zone this token can see contains {hostname}"),
        })
    }

    /// A tunnel whose configuration lives in Cloudflare, named for `label`.
    pub fn create_tunnel(&self, account: &str, label: &str) -> Result<Created, ApiError> {
        let name = tunnel_name(label);
        let body = json!({"name": name, "config_src": "cloudflare"});
        let result = self.call("POST", &format!("/accounts/{account}/cfd_tunnel"), Some(body))?;
        let text = |key: &str| result[key].as_str().filter(|t| !t.is_empty()).map(str::to_owned);
        match (text("id"), text("token")) {
            (Some(id), Some(token)) => Ok(Created { id, token }),
            (Some(id), None) => Ok(Created { token: self.token_of(account, &id)?, id }),
            _ => Err(ApiError::Unexpected("a tunnel with no id".into())),
        }
    }

    /// The connector's token for a tunnel already made — what a second
    /// Set Up uses instead of making another.
    pub fn token_of(&self, account: &str, tunnel: &str) -> Result<String, ApiError> {
        let result =
            self.call("GET", &format!("/accounts/{account}/cfd_tunnel/{tunnel}/token"), None)?;
        result
            .as_str()
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| ApiError::Unexpected("no token".into()))
    }

    /// `hostname` to the far machine's SSH port, and nothing else.
    pub fn configure(&self, account: &str, tunnel: &str, hostname: &str) -> Result<(), ApiError> {
        let body = json!({"config": {"ingress": [
            {"hostname": hostname, "service": SSH_SERVICE, "originRequest": {}},
            {"service": "http_status:404"},
        ]}});
        self.call(
            "PUT",
            &format!("/accounts/{account}/cfd_tunnel/{tunnel}/configurations"),
            Some(body),
        )?;
        Ok(())
    }

    /// The CNAME that sends `hostname` to the tunnel. One already pointing at
    /// a tunnel is pointed at this one; a record that is anything else is
    /// someone's, and is not touched.
    pub fn route(&self, zone: &str, hostname: &str, tunnel: &str) -> Result<(), ApiError> {
        let target = format!("{tunnel}.cfargotunnel.com");
        let body = json!({"type": "CNAME", "proxied": true, "name": hostname, "content": target});
        let existing =
            self.call("GET", &format!("/zones/{zone}/dns_records?name={hostname}"), None)?;
        match existing.as_array().and_then(|records| records.first()) {
            None => {
                self.call("POST", &format!("/zones/{zone}/dns_records"), Some(body))?;
            }
            Some(record)
                if record["type"] == "CNAME"
                    && record["content"]
                        .as_str()
                        .is_some_and(|c| c.ends_with(".cfargotunnel.com")) =>
            {
                let id = record["id"].as_str().unwrap_or_default();
                self.call("PUT", &format!("/zones/{zone}/dns_records/{id}"), Some(body))?;
            }
            Some(_) => {
                return Err(ApiError::Refused {
                    status: 409,
                    message: format!("{hostname} already has a DNS record that is not a tunnel's"),
                });
            }
        }
        Ok(())
    }

    pub fn health(&self, account: &str, tunnel: &str) -> Result<Health, ApiError> {
        let result = self.call("GET", &format!("/accounts/{account}/cfd_tunnel/{tunnel}"), None)?;
        Ok(health_of(&result))
    }

    /// The tunnel, and the CNAME that points at it. A record that points
    /// elsewhere is left alone.
    pub fn remove(&self, account: &str, tunnel: &str, hostname: &str) -> Result<(), ApiError> {
        if let Ok(zone) = self.zone_for(hostname) {
            let records =
                self.call("GET", &format!("/zones/{}/dns_records?name={hostname}", zone.id), None)?;
            let target = format!("{tunnel}.cfargotunnel.com");
            for record in records.as_array().into_iter().flatten() {
                if record["content"].as_str() == Some(target.as_str())
                    && let Some(id) = record["id"].as_str()
                {
                    self.call("DELETE", &format!("/zones/{}/dns_records/{id}", zone.id), None)?;
                }
            }
        }
        // Connectors still attached keep a tunnel from being deleted.
        let _ = self.call(
            "DELETE",
            &format!("/accounts/{account}/cfd_tunnel/{tunnel}/connections"),
            None,
        );
        self.call("DELETE", &format!("/accounts/{account}/cfd_tunnel/{tunnel}"), None)?;
        Ok(())
    }
}

/// A tunnel's `status`, as its connectors are.
pub(super) fn health_of(tunnel: &Value) -> Health {
    match tunnel["status"].as_str() {
        Some("healthy") => Health::Healthy,
        Some("degraded") => Health::Degraded,
        Some("down") => Health::Down,
        _ => Health::Inactive,
    }
}

/// `tether-<label>`, in what a tunnel name may hold, with a suffix so two
/// hosts with one label are two tunnels.
pub fn tunnel_name(label: &str) -> String {
    let slug: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(40)
        .collect();
    let suffix = &uuid::Uuid::new_v4().simple().to_string()[..6];
    if slug.is_empty() {
        format!("{TUNNEL_PREFIX}{suffix}")
    } else {
        format!("{TUNNEL_PREFIX}{slug}-{suffix}")
    }
}

/// The system's curl. The token, the body and any proxy go on its standard
/// input as a configuration, not on its command line.
pub struct Curl {
    /// `http://[user:password@]host:port`, or none to go direct.
    pub proxy: Option<String>,
}

impl Transport for Curl {
    fn send(
        &self,
        method: &str,
        url: &str,
        token: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value), String> {
        let authorization = format!("Bearer {token}");
        let body = body.map(Value::to_string);
        let answer = super::curl::send(&super::curl::Request {
            method,
            url,
            headers: vec![("Authorization", &authorization), ("Content-Type", "application/json")],
            body: body.as_deref(),
            proxy: self.proxy.as_deref(),
            max_time: 30,
        })?;
        Ok((answer.status, serde_json::from_slice(&answer.body).unwrap_or(Value::Null)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Table;
    use super::*;

    #[test]
    fn the_zone_is_the_longest_suffix_the_token_can_see() {
        let table = Table::default().answer(
            "GET",
            "/zones?name=example.org",
            json!([{"id": "Z", "name": "example.org", "account": {"id": "A"}}]),
        );
        let zone = Client::new("secret-token", &table).zone_for("box.lab.example.org").unwrap();
        assert_eq!(zone, Zone { id: "Z".into(), name: "example.org".into(), account: "A".into() });
        assert_eq!(
            table.asked().iter().map(|(_, p)| p.as_str()).collect::<Vec<_>>(),
            [
                "/zones?name=box.lab.example.org",
                "/zones?name=lab.example.org",
                "/zones?name=example.org"
            ]
        );
        let none = Table::default();
        assert!(matches!(
            Client::new("secret-token", &none).zone_for("box.example.org"),
            Err(ApiError::Refused { status: 404, .. })
        ));
    }

    #[test]
    fn a_tunnel_is_made_remote_managed_and_sends_only_ssh() {
        let table = Table::default()
            .answer("POST", "/accounts/A/cfd_tunnel", json!({"id": "T", "token": "run-token"}))
            .answer("PUT", "/accounts/A/cfd_tunnel/T/configurations", json!({}));
        let client = Client::new("secret-token", &table);
        let created = client.create_tunnel("A", "GPU Box").unwrap();
        assert_eq!((created.id.as_str(), created.token.as_str()), ("T", "run-token"));
        assert!(!format!("{created:?}").contains("run-token"));
        let body = table.body("POST", "/accounts/A/cfd_tunnel").unwrap();
        assert_eq!(body["config_src"], "cloudflare");
        assert!(body["name"].as_str().unwrap().starts_with("tether-gpu-box-"));

        client.configure("A", "T", "box.example.org").unwrap();
        let ingress = &table.body("PUT", "/accounts/A/cfd_tunnel/T/configurations").unwrap()["config"]
            ["ingress"];
        assert_eq!(ingress[0]["service"], "ssh://localhost:22");
        assert_eq!(ingress[0]["hostname"], "box.example.org");
        assert_eq!(ingress[1]["service"], "http_status:404", "the catch-all comes last");
    }

    #[test]
    fn a_hostname_someone_else_uses_is_not_taken_over() {
        let taken = Table::default().answer(
            "GET",
            "/zones/Z/dns_records?name=box.example.org",
            json!([{"id": "R", "type": "A", "content": "192.0.2.1"}]),
        );
        let error =
            Client::new("secret-token", &taken).route("Z", "box.example.org", "T").unwrap_err();
        assert!(matches!(error, ApiError::Refused { status: 409, .. }), "{error:?}");
        assert!(!taken.asked().iter().any(|(m, _)| m != "GET"), "nothing was written");

        let old_tunnel = Table::default().answer(
            "GET",
            "/zones/Z/dns_records?name=box.example.org",
            json!([{"id": "R", "type": "CNAME", "content": "OLD.cfargotunnel.com"}]),
        );
        Client::new("secret-token", &old_tunnel).route("Z", "box.example.org", "T").unwrap();
        let body = old_tunnel.body("PUT", "/zones/Z/dns_records/R").unwrap();
        assert_eq!(body["content"], "T.cfargotunnel.com");
        assert_eq!(body["proxied"], true);
    }

    #[test]
    fn a_refusal_carries_cloudflares_words() {
        let table = Table::default().refuse("GET", "/user/tokens/verify", "Invalid API Token");
        let error = Client::new("secret-token", &table).verify().unwrap_err();
        assert_eq!(error, ApiError::Refused { status: 400, message: "Invalid API Token".into() });
    }

    #[test]
    fn removal_takes_the_record_pointing_at_the_tunnel_and_nothing_else() {
        let table = Table::default()
            .answer("GET", "/zones?name=example.org", json!([{"id": "Z", "name": "example.org", "account": {"id": "A"}}]))
            .answer(
                "GET",
                "/zones/Z/dns_records?name=box.example.org",
                json!([{"id": "R1", "content": "T.cfargotunnel.com"}, {"id": "R2", "content": "other.cfargotunnel.com"}]),
            )
            .answer("DELETE", "/zones/Z/dns_records/R1", json!({}))
            .answer("DELETE", "/accounts/A/cfd_tunnel/T", json!({}));
        Client::new("secret-token", &table).remove("A", "T", "box.example.org").unwrap();
        let deleted: Vec<String> =
            table.asked().into_iter().filter(|(m, _)| m == "DELETE").map(|(_, p)| p).collect();
        assert_eq!(
            deleted,
            [
                "/zones/Z/dns_records/R1",
                "/accounts/A/cfd_tunnel/T/connections",
                "/accounts/A/cfd_tunnel/T"
            ]
        );
    }
}
