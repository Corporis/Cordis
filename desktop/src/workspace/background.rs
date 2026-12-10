//! A phone's continued work (`cordis_desktop_core::background`): the copies
//! running and the sessions kept are handed to the Apple services, which
//! run the system's task for each and say which the system ended. Only an
//! iPhone suspends an app that leaves the screen; elsewhere nothing is sent.

use std::time::{Duration, Instant};

use cordis_desktop_core::background::{Kind, keep_minutes, keep_question};
use cordis_desktop_core::dialog::Dialog;
use gpui::Context;
use serde_json::Value;

use super::Desktop;

/// How often running work's progress is told to the system: a task that
/// reports none for a while is ended as stalled.
const REPORT_EVERY: Duration = Duration::from_secs(1);

impl Desktop {
    /// The app left the foreground, or came back to it.
    pub(crate) fn note_foreground(&mut self) {
        let now = Instant::now();
        let away = self.background.away;
        self.background.away =
            if self.foreground { away.returning(now) } else { away.leaving(now) };
    }

    /// The system's tasks brought up to date with what is running, and
    /// kept up to date for as long as anything is.
    pub(crate) fn keep_working(&mut self, cx: &mut Context<Self>) {
        if self.tell_work(false, cx).0 && !std::mem::replace(&mut self.background.reporting, true) {
            self.report_on_a_timer(cx);
        }
    }

    /// Keep in Background: asks how long, or, while sessions are kept,
    /// stops keeping them.
    pub(crate) fn keep_in_background(&mut self, cx: &mut Context<Self>) {
        if !crate::platform::KEEPS_IN_BACKGROUND {
            return;
        }
        if self.background.keeping() {
            self.background.stop_keeping();
            self.keep_working(cx);
            return;
        }
        let dialog = keep_question();
        let asker = self.asker(None);
        cx.spawn(async move |this, cx| {
            let Some(minutes) = asker.ask(dialog).await.as_ref().and_then(keep_minutes) else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.background.keep_for(Instant::now(), minutes);
                this.sync(cx);
            });
        })
        .detach();
    }

    /// Whether the terminal in front, or any, can be kept: one is live.
    pub(crate) fn can_keep(&self) -> bool {
        self.background.keeping() || self.terminals.lives().any(|(id, _)| self.is_live(id))
    }

    fn report_on_a_timer(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REPORT_EVERY).await;
                let more = this.update(cx, |this, cx| {
                    let (more, changed) = this.tell_work(true, cx);
                    if !more {
                        this.background.reporting = false;
                    }
                    if changed {
                        this.sync(cx);
                    }
                    more
                });
                if !matches!(more, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Hands the Apple services the work wanted now: what starts and ends,
    /// and with `progress` how far it is. Whether any is wanted, and
    /// whether the system ended some — which the window shows.
    fn tell_work(&mut self, progress: bool, cx: &mut Context<Self>) -> (bool, bool) {
        if !crate::platform::KEEPS_IN_BACKGROUND {
            return (false, false);
        }
        let hosts = self.live_hosts();
        let wanted = self.background.wanted(Instant::now(), &hosts);
        let more = !wanted.is_empty();
        let Some(work) = self.background.to_send(wanted, progress) else { return (more, false) };
        let request = serde_json::json!({"action": "continuedWork", "work": work});
        match crate::platform::apple_service(&request) {
            Some(Ok(answer)) => (more, self.heard(&answer, cx)),
            Some(Err(error)) => {
                eprintln!("cordis-desktop: continued work: {error}");
                (more, false)
            }
            None => (more, false),
        }
    }

    /// What the Apple services said: the tasks the system ended — expired,
    /// or the person's Stop — are over here too, quietly; a keep the system
    /// would not start is said. A copy it would not continue goes on while
    /// the app is in front, as before.
    fn heard(&mut self, answer: &Value, cx: &mut Context<Self>) -> bool {
        let kinds = |key: &str| -> Vec<Kind> {
            answer[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|name| name.as_str().and_then(Kind::named))
                .collect()
        };
        let ended = kinds("ended");
        let mut changed = !ended.is_empty();
        self.background.ended(&ended);
        if let Some(refused) = answer["refused"].as_object() {
            if let Some(reason) = refused.get("keep").and_then(Value::as_str) {
                self.background.stop_keeping();
                self.tell(Dialog::notice("Could Not Keep in Background", reason), cx);
                changed = true;
            }
            if let Some(reason) = refused.get("transfer").and_then(Value::as_str) {
                eprintln!("cordis-desktop: continued work: copies: {reason}");
            }
        }
        changed
    }

    /// The hosts with a live session, each once, in the order first seen.
    fn live_hosts(&self) -> Vec<String> {
        let mut ids: Vec<_> = self.terminals.lives().map(|(id, _)| id).collect();
        ids.sort_by_key(|id| id.0);
        let mut names: Vec<String> = Vec::new();
        for id in ids.into_iter().filter(|id| self.is_live(*id)) {
            let name = self.host_name(id);
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }
}
