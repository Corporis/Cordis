//! A terminal's program asking for a person — the bell, a notification
//! (OSC 9, OSC 777) — while nobody watches it, and the work it reports
//! (OSC 9;4). Its chip carries a bell until it is seen and a line for the
//! work; the system is told, and a click there brings it forward. And a
//! password prompt in front guards the keyboard while it waits.

use cordis_core::terminal::{Notice, Progress};
use cordis_desktop_core::split::PaneId;
use cordis_ui::{Meter, MeterTone};
use gpui::{Context, Window};

use super::Desktop;

impl Desktop {
    pub(super) fn terminal_notice(&mut self, id: PaneId, notice: &Notice, cx: &mut Context<Self>) {
        let brief = matches!(notice, Notice::Finished(took) if *took < LONG_COMMAND);
        if brief || self.watched(id) {
            return;
        }
        let Some(record) = self.terminals.get_mut(id) else { return };
        let first = !record.attention.waiting;
        record.attention.waiting = true;
        // A bell is said once until the terminal is seen; words every time.
        if first || !matches!(notice, Notice::Bell) {
            self.notify_terminal(id, notice, cx);
        }
        if first {
            self.sync_tab_chips(cx);
        }
    }

    pub(super) fn terminal_progress(
        &mut self,
        id: PaneId,
        progress: Option<Progress>,
        cx: &mut Context<Self>,
    ) {
        let Some(record) = self.terminals.get_mut(id) else { return };
        if record.attention.progress != progress {
            record.attention.progress = progress;
            self.sync_tab_chips(cx);
            self.show_system_progress();
            self.publish_living(cx);
        }
    }

    /// How much of the files pasted into `id` has reached the far side, in
    /// percent; `None` once they have, or failed.
    pub(super) fn sending_progress(
        &mut self,
        id: PaneId,
        done: Option<u8>,
        cx: &mut Context<Self>,
    ) {
        let Some(record) = self.terminals.get_mut(id) else { return };
        if record.attention.sending != done {
            record.attention.sending = done;
            self.sync_tab_chips(cx);
        }
    }

    /// The Live Activities brought up to date: the plugins at work and the
    /// terminals whose programs say how far they are.
    pub(crate) fn publish_living(&mut self, cx: &mut Context<Self>) {
        let terminals = self.living_terminals();
        if let Some(Err(error)) = self.plugins.publish_living(terminals) {
            self.fail("Could Not Show Activity", &error, cx);
        }
    }

    fn living_terminals(&self) -> Vec<cordis_desktop_core::live::Live> {
        self.terminals
            .ids()
            .filter_map(|id| {
                let Meter { done, tone } = meter(self.terminals.get(id)?.attention.progress)?;
                let tint = match tone {
                    MeterTone::Working => ACCENT,
                    MeterTone::Failed => DANGER,
                    MeterTone::Paused => WARNING,
                    MeterTone::Sending => PRESENCE,
                };
                let title = self.title_of(id).unwrap_or_else(|| self.host_name(id));
                Some(cordis_desktop_core::live::terminal(id.0, &title, done, tint))
            })
            .collect()
    }

    /// A terminal's Live Activity, tapped: that terminal, in front.
    pub(crate) fn open_terminal_activity(
        &mut self,
        key: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = PaneId(key);
        if self.terminals.get(id).is_none() {
            return;
        }
        window.activate_window();
        self.show_pane(id, cx);
        self.show_terminal(window, cx);
    }

    /// Broadcast Input, on or off for the tab in front.
    pub(crate) fn toggle_broadcast(&mut self) {
        let Some(page) = self.shown().and_then(|id| self.workspaces.containing(id)) else {
            return;
        };
        let page = page.id;
        if !self.broadcasting.remove(&page) {
            self.broadcasting.insert(page);
        }
    }

    /// The tab in front broadcasts what is typed in it.
    pub(crate) fn broadcasts(&self) -> bool {
        self.shown()
            .and_then(|id| self.workspaces.containing(id))
            .is_some_and(|page| self.broadcasting.contains(&page.id))
    }

    /// Show terminal progress on the Dock or taskbar.
    pub(super) fn show_system_progress(&self) {
        let all = self
            .terminals
            .ids()
            .filter_map(|id| self.terminals.get(id).and_then(|record| record.attention.progress));
        #[cfg(windows)]
        crate::platform::show_taskbar_progress(all);
        #[cfg(not(windows))]
        crate::platform::dock_badge(dock_label(all).as_deref());
    }

    /// The terminals on screen, in the window in front, have been seen.
    pub(super) fn mark_seen(&mut self) {
        if !self.foreground {
            return;
        }
        let Some(page) = self.shown().and_then(|id| self.workspaces.containing(id)) else {
            return;
        };
        for id in page.terminals.clone() {
            if let Some(record) = self.terminals.get_mut(id) {
                record.attention.waiting = false;
            }
        }
    }

    /// Secure keyboard entry while the terminal in front, in the window in
    /// front, waits at a password prompt; off the moment it does not.
    pub(super) fn guard_keyboard(&mut self) {
        let asks = self
            .shown()
            .filter(|id| self.is_live(*id))
            .and_then(|id| self.terminals.live(id).map(|pane| pane.session.asks_secret()));
        let guard = self.foreground && asks == Some(true);
        if guard != self.guarding {
            self.guarding = guard;
            crate::platform::guard_keyboard(guard);
        }
    }

    /// A terminal's screen changed: the guard follows its prompt.
    pub(super) fn guard_changed(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if self.shown() != Some(id) {
            return;
        }
        let was = self.guarding;
        self.guard_keyboard();
        if self.guarding != was {
            self.sync(cx);
        }
    }

    /// A terminal's notification, clicked.
    #[cfg(any(target_os = "macos", target_os = "ios", windows))]
    pub(crate) fn activate_terminal_notification(
        &mut self,
        key: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = PaneId(key);
        if self.terminals.get(id).is_none() {
            return;
        }
        // Bring back the workspace even when it has been hidden.
        crate::platform::reveal();
        window.activate_window();
        self.show_pane(id, cx);
    }

    /// On screen, in the window in front: a person is looking at it.
    fn watched(&self, id: PaneId) -> bool {
        let shown = self.shown().and_then(|shown| self.workspaces.containing(shown));
        self.foreground && shown.is_some_and(|page| page.terminals.contains(&id))
    }

    /// The system's notification, once it allows them: the terminal and its
    /// host for a title, the program's words for the body.
    #[cfg(any(target_os = "macos", target_os = "ios", windows))]
    fn notify_terminal(&self, id: PaneId, notice: &Notice, _cx: &mut Context<Self>) {
        let terminal = self.title_of(id).unwrap_or_default();
        let host = self.host_name(id);
        let title = if terminal.is_empty() { host } else { format!("{terminal} — {host}") };
        let body = match notice {
            Notice::Bell => "Bell".to_owned(),
            Notice::Message { title, body } if title.is_empty() => body.clone(),
            Notice::Message { title, body } if body.is_empty() => title.clone(),
            Notice::Message { title, body } => format!("{title}: {body}"),
            Notice::Finished(took) => format!("Done in {}", took_text(*took)),
        };
        #[cfg(windows)]
        crate::platform::notifications::deliver_terminal(id.0, &title, &body);
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            let (allowed, answer) = tokio::sync::oneshot::channel();
            crate::platform::notifications::permission(true, allowed);
            _cx.spawn(async move |_, _| {
                if answer.await == Ok(true) {
                    crate::platform::notifications::deliver_terminal(id.0, &title, &body);
                }
            })
            .detach();
        }
    }

    /// These platforms show the notification in the tab.
    #[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
    fn notify_terminal(&self, _: PaneId, _: &Notice, _: &mut Context<Self>) {}
}

/// The system's blue, red and orange: a Live Activity's tint for work
/// going, failed or paused, as the tab's line colours it.
use cordis_ui::ink::system::{BLUE as ACCENT, GREEN as PRESENCE, ORANGE as WARNING, RED as DANGER};

/// A command that ran this long, finished while nobody watched, is said.
const LONG_COMMAND: std::time::Duration = std::time::Duration::from_secs(10);

/// How long a command ran, as a notification says it: `42s`, `3m 05s`,
/// `1h 02m`.
#[cfg_attr(not(any(target_os = "macos", target_os = "ios", windows)), allow(dead_code))]
fn took_text(took: std::time::Duration) -> String {
    let seconds = took.as_secs();
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s:02}s"),
        (h, m, _) => format!("{h}h {m:02}m"),
    }
}

/// The Dock's badge for the work under way in every terminal: `!` when
/// any failed, else the least done, as a percent. Work that does not say
/// how far it is shows nothing; the chips already do.
#[cfg(any(not(windows), test))]
pub(super) fn dock_label(all: impl Iterator<Item = Progress>) -> Option<String> {
    let mut least: Option<u8> = None;
    for progress in all {
        match progress {
            Progress::Failed(_) => return Some("!".into()),
            Progress::Part(done) | Progress::Paused(Some(done)) => {
                least = Some(least.map_or(done, |least| least.min(done)));
            }
            Progress::Going | Progress::Paused(None) => {}
        }
    }
    least.map(|done| format!("{done}%"))
}

/// What a chip's foot shows: files being pasted, while they go, else its
/// program's progress.
pub(super) fn chip_meter(sending: Option<u8>, progress: Option<Progress>) -> Option<Meter> {
    sending
        .map(|done| Meter { done: Some(done), tone: MeterTone::Sending })
        .or_else(|| meter(progress))
}

/// A program's progress as its chip draws it.
pub(super) fn meter(progress: Option<Progress>) -> Option<Meter> {
    let (done, tone) = match progress? {
        Progress::Part(done) => (Some(done), MeterTone::Working),
        Progress::Going => (None, MeterTone::Working),
        Progress::Failed(done) => (done, MeterTone::Failed),
        Progress::Paused(done) => (done, MeterTone::Paused),
    };
    Some(Meter { done, tone })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_long_a_command_ran_reads_at_a_glance() {
        let secs = std::time::Duration::from_secs;
        assert_eq!(took_text(secs(42)), "42s");
        assert_eq!(took_text(secs(185)), "3m 05s");
        assert_eq!(took_text(secs(3720)), "1h 02m");
    }

    #[test]
    fn the_dock_shows_the_least_done_or_a_failure() {
        assert_eq!(dock_label([].into_iter()), None);
        assert_eq!(dock_label([Progress::Going].into_iter()), None);
        let some = [Progress::Part(70), Progress::Paused(Some(20)), Progress::Going];
        assert_eq!(dock_label(some.into_iter()).as_deref(), Some("20%"));
        let failed = [Progress::Part(70), Progress::Failed(None)];
        assert_eq!(dock_label(failed.into_iter()).as_deref(), Some("!"));
    }

    #[test]
    fn progress_is_drawn_in_its_tone() {
        assert_eq!(meter(None), None);
        // A paste on its way takes the chip's foot over its program's progress.
        assert_eq!(
            chip_meter(Some(30), Some(Progress::Part(80))),
            Some(Meter { done: Some(30), tone: MeterTone::Sending })
        );
        assert_eq!(chip_meter(None, Some(Progress::Part(80))), meter(Some(Progress::Part(80))));
        assert_eq!(
            meter(Some(Progress::Part(40))),
            Some(Meter { done: Some(40), tone: MeterTone::Working })
        );
        assert_eq!(
            meter(Some(Progress::Going)),
            Some(Meter { done: None, tone: MeterTone::Working })
        );
        assert_eq!(
            meter(Some(Progress::Failed(None))),
            Some(Meter { done: None, tone: MeterTone::Failed })
        );
    }
}
