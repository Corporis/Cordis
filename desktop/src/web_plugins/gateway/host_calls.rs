//! What a page asks of the host itself: focus, notices, questions, the
//! clipboard, the Finder, its settings and its terminal.

use std::sync::atomic::Ordering;

use serde_json::{Value, json};
#[cfg(all(feature = "gui", target_os = "macos"))]
use tether_plugin::BoxFuture;
use tether_plugin::{FocusRequest, Focused, Notification};

#[cfg(all(feature = "gui", target_os = "macos"))]
use super::queue_event;
use super::validate::{err, notice, object, ok, terminal_target, wait};
use super::{Bridge, MAX_BODY, MAX_TITLE};
use crate::web_plugins::fits;

const MAX_VERB: usize = 32;
const MAX_COPY: usize = 16 * 1024;

impl Bridge {
    pub(super) fn focus(&self, payload: &str) -> String {
        if !self.attended() {
            return err("permissionDenied");
        }
        let Ok(map) = object(payload) else { return err("malformed") };
        let target = match map.get("target") {
            None => None,
            Some(raw) => match terminal_target(raw) {
                Some(target) => Some(target),
                None => return err("malformed"),
            },
        };
        let directory = map.get("directory").and_then(Value::as_str);
        if directory.is_some_and(|path| {
            !path.starts_with('/') || !fits(path, 1, 1024) || path.contains("..")
        }) {
            return err("malformed");
        }
        let url = map.get("url").and_then(Value::as_str);
        if url.is_some_and(|url| !fits(url, 1, 2048) || !url.contains("://")) {
            return err("malformed");
        }
        if target.is_none() && directory.is_none() && url.is_none() {
            return err("malformed");
        }
        let request = FocusRequest {
            target,
            directory: directory.map(str::to_owned),
            url: url.map(str::to_owned),
        };
        let focused = match wait(self.host.focus(request)) {
            Focused::Tab => "tab",
            Focused::Url => "url",
            Focused::None => "none",
        };
        ok(json!({"focused":focused}))
    }

    #[cfg(all(feature = "gui", target_os = "macos"))]
    fn event_after<T: Send + 'static>(
        &self,
        answer: BoxFuture<T>,
        event: impl FnOnce(T) -> Value + Send + 'static,
    ) {
        let events = self.events.clone();
        let host = self.host.clone();
        self.host.spawn(Box::pin(async move {
            queue_event(&events, &*host, event(answer.await), true);
        }));
    }

    pub(super) fn notify(&self, payload: &str) -> String {
        let Ok(map) = object(payload) else { return err("malformed") };
        let Ok((title, body)) = notice(&map) else { return err("malformed") };
        let Some(id) = map.get("id") else {
            self.host.notify(&title, &body);
            return ok(json!({}));
        };
        if self.web.status.is_none() {
            return err("permissionDenied");
        }
        let Some(id) = id.as_str().filter(|id| fits(id, 1, MAX_BODY)) else {
            return err("malformed");
        };
        let activation = match map.get("activation") {
            None => None,
            Some(token) => {
                let Some(token) = token.as_str().filter(|token| fits(token, 1, MAX_BODY)) else {
                    return err("malformed");
                };
                Some(token.to_owned())
            }
        };
        let answer = self.host.deliver_notification(Notification {
            title,
            body,
            sound: map.get("sound").and_then(Value::as_bool).unwrap_or(true),
            activation,
        });
        #[cfg(all(feature = "gui", target_os = "macos"))]
        {
            let id = id.to_owned();
            self.event_after(
                answer,
                move |delivered| json!({"type":"notificationResult","id":id,"delivered":delivered}),
            );
            ok(Value::Null)
        }
        #[cfg(not(all(feature = "gui", target_os = "macos")))]
        {
            let _ = (id, answer);
            err("unavailable")
        }
    }

    pub(super) fn notification_permission(&self) -> String {
        if self.web.status.is_none() {
            return err("permissionDenied");
        }
        ok(json!({"authorized":wait(self.host.notification_permission(false))}))
    }

    #[cfg(all(feature = "gui", target_os = "macos"))]
    pub(super) fn request_notifications(&self) -> String {
        if self.web.status.is_none() {
            return err("permissionDenied");
        }
        let answer = self.host.notification_permission(true);
        self.event_after(
            answer,
            |authorized| json!({"type":"notificationPermission","authorized":authorized}),
        );
        ok(Value::Null)
    }

    #[cfg(all(feature = "gui", target_os = "macos"))]
    pub(super) fn ensure_companion(&self) -> String {
        let Some(url) = &self.web.settings_url else { return err("permissionDenied") };
        if self.web.status.is_none()
            || !self.network_urls.iter().any(|url| self.host.network_allowed(url))
        {
            return err("consentDenied");
        }
        let answer = self.host.ensure_companion(url);
        self.host.spawn(Box::pin(async move {
            answer.await;
        }));
        ok(Value::Null)
    }

    pub(super) fn settings_snapshot(&self) -> String {
        let Some(url) = &self.web.settings_url else { return err("permissionDenied") };
        ok(wait(self.host.companion_settings(url))
            .and_then(|value| serde_json::from_str::<Value>(&value).ok())
            .unwrap_or(Value::Null))
    }

    pub(super) fn open_settings(&self) -> String {
        let Some(url) = &self.web.settings_url else { return err("permissionDenied") };
        if self.host.open_settings(url) { ok(Value::Null) } else { err("unavailable") }
    }

    pub(super) fn copy_text(&self, payload: &str) -> String {
        if !self.attended() {
            return err("permissionDenied");
        }
        let Ok(map) = object(payload) else { return err("malformed") };
        let Some(text) =
            map.get("text").and_then(Value::as_str).filter(|value| value.len() <= MAX_COPY)
        else {
            return err("malformed");
        };
        let text = text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
        self.host.copy_text(text);
        ok(Value::Null)
    }

    pub(super) fn reveal_file(&self, payload: &str) -> String {
        if !self.attended() {
            return err("permissionDenied");
        }
        let Ok(map) = object(payload) else { return err("malformed") };
        let Some(path) = map.get("path").and_then(Value::as_str).filter(|path| {
            path.starts_with('/')
                && fits(path, 1, 1024)
                && !path.split('/').any(|part| part == "..")
        }) else {
            return err("malformed");
        };
        // Not awaited: whether a file is there is not the page's to learn.
        drop(self.host.reveal_file(path.to_owned()));
        ok(Value::Null)
    }

    pub(super) fn ask(&self, payload: &str) -> String {
        let Ok(map) = object(payload) else { return err("malformed") };
        let Some(title) = map.get("title").and_then(Value::as_str) else {
            return err("malformed");
        };
        if !fits(title, 1, MAX_TITLE) {
            return err("malformed");
        }
        let verb = match map.get("verb").and_then(Value::as_str) {
            None => "OK",
            Some(verb) if fits(verb, 1, MAX_VERB) => verb,
            Some(_) => return err("malformed"),
        };
        let yes = wait(self.host.confirm(title, verb));
        ok(json!({ "action": if yes { 1 } else { 0 } }))
    }

    pub(super) fn reconnect(&self) -> String {
        let Some(surface) = &self.web.surface else { return err("unavailable") };
        if !wait(surface.reconnect()) {
            return err("unavailable");
        }
        self.set_connected(true);
        ok(self.context_value())
    }

    /// The Mac host's shape: a page opened against no tab has no `hostID`.
    pub(super) fn context_value(&self) -> Value {
        let mut context = json!({
            "hostLabel": self.web.host_label,
            "shellLabel": self.shell_label(),
            "connected": self.web.connected.load(Ordering::SeqCst),
        });
        if !self.web.host_id.is_empty() {
            context["hostID"] = Value::from(self.web.host_id.as_str());
        }
        context
    }

    fn shell_label(&self) -> String {
        let Some(surface) = &self.web.surface else { return String::new() };
        surface
            .tty()
            .filter(|text| !text.is_empty())
            .or_else(|| surface.directory())
            .unwrap_or_default()
    }
}
