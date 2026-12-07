//! The network calls a page makes, to the URLs its manifest declared.

#[cfg(any(target_os = "macos", windows))]
use serde_json::{Value, json};

use super::Bridge;
use super::validate::err;
#[cfg(any(target_os = "macos", windows))]
use super::validate::{object, ok};
#[cfg(any(target_os = "macos", windows))]
use crate::web_plugins::{manifest, network::Network};

impl Bridge {
    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn network_call(&self, method: &str, payload: &str) -> String {
        let Ok(map) = object(payload) else { return err("malformed") };
        if method == "network.closeStream" {
            let Some(id) = map
                .get("stream")
                .and_then(Value::as_str)
                .and_then(|value| uuid::Uuid::parse_str(value).ok())
            else {
                return err("invalidStream");
            };
            return if self.network.close(Some(id)) {
                ok(Value::Null)
            } else {
                err("invalidStream")
            };
        }
        let writes = matches!(method, "network.post" | "network.put");
        if writes && !self.network_writes {
            return err("permissionDenied");
        }
        let Some(url) = map.get("url").and_then(Value::as_str).and_then(manifest::network_url)
        else {
            return err("permissionDenied");
        };
        if !self.network_urls.iter().any(|declared| declared == url.as_str()) {
            return err("permissionDenied");
        }
        if !self.host.network_allowed(url.as_str()) {
            return err("consentDenied");
        }
        if writes {
            let body = map.get("body");
            if body.is_some_and(|body| !body.is_object() || body.to_string().len() > 64 * 1024)
                || (method == "network.put" && body.is_none())
            {
                return err("malformed");
            }
            let verb = if method == "network.post" { "POST" } else { "PUT" };
            match Network::write(&url, verb, body) {
                Ok(()) => ok(Value::Null),
                Err(reason) => err(reason),
            }
        } else {
            match self.network.prepare(url) {
                Ok(id) => ok(json!({"stream":id})),
                Err(reason) => err(reason),
            }
        }
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    pub(super) fn network_call(&self, _method: &str, _payload: &str) -> String {
        err("unavailable")
    }
}
