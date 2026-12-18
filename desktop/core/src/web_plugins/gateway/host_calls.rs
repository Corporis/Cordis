//! What a page asks of the host itself: focus, notices, questions, the
//! clipboard, the Finder, its settings and its terminal.

use std::sync::atomic::Ordering;

#[cfg(any(target_os = "macos", windows))]
use cordis_plugin::BoxFuture;
use cordis_plugin::{FocusRequest, Focused, Notice, Notification};
use serde_json::{Value, json};

#[cfg(any(target_os = "macos", windows))]
use super::queue_event;
use super::validate::{activation, err, notice, object, ok, terminal_target, wait};
use super::{Bridge, MAX_BODY, MAX_TITLE};
use crate::web_plugins::fits;

const MAX_VERB: usize = 32;
const MAX_COPY: usize = 16 * 1024;
/// How many notices for other devices a page may send in [`DEVICE_NOTICE_SPAN`].
#[cfg(any(target_os = "macos", windows))]
pub(super) const DEVICE_NOTICES: usize = 6;
#[cfg(any(target_os = "macos", windows))]
pub(super) const DEVICE_NOTICE_SPAN: std::time::Duration = std::time::Duration::from_secs(60);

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

    #[cfg(any(target_os = "macos", windows))]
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

    /// `host.notice`: a note in the window, nothing more.
    pub(super) fn notice(&self, payload: &str) -> String {
        let Ok(map) = object(payload) else { return err("malformed") };
        let (Ok((title, body)), Ok(activation)) = (notice(&map), activation(&map)) else {
            return err("malformed");
        };
        self.host.notice(Notice { title, body, activation });
        ok(Value::Null)
    }

    /// `host.notify`: the system's notification, and only that. `id` names
    /// it in the `notificationResult` the page hears once the system answers.
    pub(super) fn notify(&self, payload: &str) -> String {
        if self.web.status.is_none() {
            return err("permissionDenied");
        }
        let Ok(map) = object(payload) else { return err("malformed") };
        let (Ok((title, body)), Ok(activation)) = (notice(&map), activation(&map)) else {
            return err("malformed");
        };
        let Some(id) = map.get("id").and_then(Value::as_str).filter(|id| fits(id, 1, MAX_BODY))
        else {
            return err("malformed");
        };
        let answer = self.host.deliver_notification(Notification {
            title,
            body,
            sound: map.get("sound").and_then(Value::as_bool).unwrap_or(true),
            activation,
        });
        #[cfg(any(target_os = "macos", windows))]
        {
            let id = id.to_owned();
            self.event_after(
                answer,
                move |delivered| json!({"type":"notificationResult","id":id,"delivered":delivered}),
            );
            ok(Value::Null)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (id, answer);
            err("unavailable")
        }
    }

    /// `host.notifyDevices`: a notification on the person's other devices,
    /// for a page that declared `devices.notify`; a tap there opens
    /// `target`, a terminal as `host.focus` names one. `id` names it in the
    /// `notificationResult` the page hears: delivered once it is handed to
    /// iCloud to send. At most [`DEVICE_NOTICES`] in any [`DEVICE_NOTICE_SPAN`]
    /// per page; past that the call is `tooMany` and nothing is sent.
    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn notify_devices(&self, payload: &str) -> String {
        if !self.web.devices {
            return err("permissionDenied");
        }
        let Ok(map) = object(payload) else { return err("malformed") };
        let Ok((title, body)) = notice(&map) else { return err("malformed") };
        let Some(id) = map.get("id").and_then(Value::as_str).filter(|id| fits(id, 1, MAX_BODY))
        else {
            return err("malformed");
        };
        let target = match map.get("target") {
            None => None,
            Some(raw) => match terminal_target(raw) {
                Some(target) => Some(target),
                None => return err("malformed"),
            },
        };
        if !self.room_for_device_notice(std::time::Instant::now()) {
            return err("tooMany");
        }
        let notice = Notification { title, body, sound: true, activation: None };
        let answer = self.host.notify_devices(notice, target);
        let id = id.to_owned();
        self.event_after(
            answer,
            move |delivered| json!({"type":"notificationResult","id":id,"delivered":delivered}),
        );
        ok(Value::Null)
    }

    /// Whether one more notice for other devices fits at `now`; if so, it
    /// is counted.
    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn room_for_device_notice(&self, now: std::time::Instant) -> bool {
        let mut sent = self.device_notices.lock().unwrap_or_else(|poison| poison.into_inner());
        while sent
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= DEVICE_NOTICE_SPAN)
        {
            sent.pop_front();
        }
        if sent.len() >= DEVICE_NOTICES {
            return false;
        }
        sent.push_back(now);
        true
    }

    pub(super) fn notification_permission(&self) -> String {
        if self.web.status.is_none() {
            return err("permissionDenied");
        }
        ok(json!({"authorized":wait(self.host.notification_permission(false))}))
    }

    #[cfg(any(target_os = "macos", windows))]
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

    /// The companion's address, when the manifest declared `companion` and
    /// the person allowed it; otherwise the refusal a page hears.
    fn companion(&self) -> Result<&str, String> {
        let declared = self.web.settings_url.as_deref().filter(|_| self.web.companion);
        let Some(url) = declared else { return Err(err("permissionDenied")) };
        if self.host.network_allowed(url) { Ok(url) } else { Err(err("consentDenied")) }
    }

    /// `host.ensureCompanion`: starts the companion app's service. Not awaited.
    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn ensure_companion(&self) -> String {
        let url = match self.companion() {
            Ok(url) => url,
            Err(refused) => return refused,
        };
        let answer = self.host.ensure_companion(url);
        self.host.spawn(Box::pin(async move {
            if !answer.await {
                eprintln!("cordis-desktop: plugins: the companion service did not start");
            }
        }));
        ok(Value::Null)
    }

    /// `host.settingsSnapshot`: what the companion app publishes, or null.
    pub(super) fn settings_snapshot(&self) -> String {
        let url = match self.companion() {
            Ok(url) => url,
            Err(refused) => return refused,
        };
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
