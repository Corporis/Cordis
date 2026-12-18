//! What a page sends, checked before the host acts on it, and the shape of
//! every answer.

use std::task::{Context, Poll};
use std::time::Duration;

use cordis_plugin::{BoxFuture, TerminalTarget};
use serde_json::{Map, Value, json};

use super::{MAX_BODY, MAX_KEY, MAX_TITLE};
use crate::web_plugins::fits;

const DEPTH: usize = 8;

pub(super) fn notice(map: &Map<String, Value>) -> Result<(String, String), ()> {
    let title = map.get("title").and_then(Value::as_str).ok_or(())?;
    if !fits(title, 1, MAX_TITLE) {
        return Err(());
    }
    let body = match map.get("body").and_then(Value::as_str) {
        None => "",
        Some(body) if fits(body, 0, MAX_BODY) => body,
        Some(_) => return Err(()),
    };
    Ok((title.to_owned(), body.to_owned()))
}

/// What a click on a notice or a notification hands back to the plugin.
pub(super) fn activation(map: &Map<String, Value>) -> Result<Option<String>, ()> {
    match map.get("activation") {
        None => Ok(None),
        Some(token) => match token.as_str() {
            Some(token) if fits(token, 1, MAX_BODY) => Ok(Some(token.to_owned())),
            _ => Err(()),
        },
    }
}

pub(super) fn key_of(payload: &str) -> Result<String, ()> {
    let map = object(payload)?;
    let key = map.get("key").and_then(Value::as_str).ok_or(())?;
    if !valid_key(key) {
        return Err(());
    }
    Ok(key.to_owned())
}

pub(super) fn valid_key(key: &str) -> bool {
    fits(key, 1, MAX_KEY) && !key.starts_with(crate::plugins::HOST_KEYS)
}

pub(super) fn json_value(payload: &str) -> Result<Value, ()> {
    let value: Value = serde_json::from_str(payload).map_err(|_| ())?;
    if within_depth(&value, DEPTH) { Ok(value) } else { Err(()) }
}

pub(super) fn object(payload: &str) -> Result<Map<String, Value>, ()> {
    match json_value(payload)? {
        Value::Object(map) => Ok(map),
        _ => Err(()),
    }
}

fn within_depth(value: &Value, max: usize) -> bool {
    fn walk(value: &Value, left: usize) -> bool {
        if left == 0 {
            return false;
        }
        match value {
            Value::Array(items) => items.iter().all(|item| walk(item, left - 1)),
            Value::Object(map) => map.values().all(|item| walk(item, left - 1)),
            _ => true,
        }
    }
    walk(value, max)
}

pub(super) fn ok(value: Value) -> String {
    json!({"ok": true, "value": value}).to_string()
}

pub(super) fn err(error: &str) -> String {
    json!({"ok": false, "error": error}).to_string()
}

/// Polls until `future` is ready. The page thread calls this; the window
/// thread must not, or a question that waits on that thread never answers.
pub(super) fn wait<T>(future: BoxFuture<T>) -> T {
    let mut future = std::pin::pin!(future);
    let waker = std::task::Waker::noop();
    let mut context = Context::from_waker(waker);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => return value,
            Poll::Pending => std::thread::sleep(Duration::from_millis(2)),
        }
    }
}

pub(in crate::web_plugins) fn terminal_target(value: &Value) -> Option<TerminalTarget> {
    let host = value["host"].as_str()?;
    let terminal = value["terminal"].as_str()?;
    (fits(host, 1, 255)
        && host == host.to_lowercase()
        && !host.chars().any(char::is_whitespace)
        && fits(terminal, 6, 256)
        && terminal.starts_with("/dev/"))
    .then(|| TerminalTarget::new(host, terminal))
}
