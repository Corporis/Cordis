//! The strings a page keeps with the host, when its manifest asks for storage.

use serde_json::{Value, json};

use super::Bridge;
use super::validate::{err, key_of, object, ok, valid_key};

const MAX_VALUE: usize = 64 * 1024;

impl Bridge {
    pub(super) fn storage_get(&self, payload: &str) -> String {
        if !self.web.storage {
            return err("refused");
        }
        let Ok(key) = key_of(payload) else { return err("malformed") };
        ok(json!({ "value": self.host.get(&key) }))
    }

    pub(super) fn storage_set(&self, payload: &str) -> String {
        if !self.web.storage {
            return err("refused");
        }
        let Ok(map) = object(payload) else { return err("malformed") };
        let Some(key) = map.get("key").and_then(Value::as_str).filter(|key| valid_key(key)) else {
            return err("malformed");
        };
        let Some(value) = map.get("value").and_then(Value::as_str) else {
            return err("malformed");
        };
        if value.len() > MAX_VALUE || value.chars().any(char::is_control) {
            return err("malformed");
        }
        // The host keeps a bounded amount for each plugin, and only what it could write.
        match self.host.set(key, value) {
            Ok(()) => ok(json!({})),
            Err(_) => err("refused"),
        }
    }
}
