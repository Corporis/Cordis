//! The settings that follow the Apple ID, between `window.json` and the
//! Apple services' iCloud key-value store (`synced_settings`). What iCloud
//! brought is taken into `window.json` and shown at once; what changed here
//! is handed over at the next poll.
//!
//! A fresh install hands over nothing it did not change: its defaults are
//! not the person's settings, and must not replace the ones iCloud keeps
//! for them before those have arrived.

use std::time::SystemTime;

use cordis_desktop_core::quick::{self, Preferences};
use cordis_desktop_core::synced_settings::{self, Settings};
use gpui::Context;
use serde_json::json;

use crate::{platform, workspace::Desktop};

/// Where the settings stand with iCloud.
#[derive(Default)]
pub(crate) struct SyncedSettings {
    /// What iCloud was last seen to hold, with what was handed over since:
    /// none until it has been read once.
    known: Option<Settings>,
    /// `window.json` as last compared: unchanged, there is nothing to hand.
    compared: Option<SystemTime>,
    /// There was no `window.json` at launch: a new install, or the app's
    /// data deleted.
    fresh: bool,
}

impl SyncedSettings {
    pub(crate) fn at_launch() -> Self {
        Self { fresh: quick::saved_at().is_none(), ..Self::default() }
    }
}

const NOT_SYNCED: &str = "Could Not Sync Settings";

impl Desktop {
    /// The settings iCloud holds, taken into `window.json` where they
    /// differ, and shown.
    pub(crate) fn take_settings(&mut self, cx: &mut Context<Self>) {
        let cloud: Settings = match platform::apple_service(&json!({"action":"takeSettings"})) {
            None => return,
            Some(Err(error)) => return self.fail(NOT_SYNCED, &error, cx),
            Some(Ok(value)) => serde_json::from_value(value).unwrap_or_default(),
        };
        let here = Preferences::load();
        let taken = synced_settings::with_synced(&here, &cloud);
        if taken != here {
            if let Err(error) = taken.try_save() {
                return self.fail(NOT_SYNCED, &error.to_string(), cx);
            }
            self.show_synced(&taken, cx);
        }
        let mut known = cloud;
        // A new install's defaults stay here until the person changes one.
        if std::mem::take(&mut self.apple.settings.fresh) {
            for (name, value) in synced_settings::synced(&taken) {
                known.entry(name).or_insert(value);
            }
        }
        self.apple.settings.known = Some(known);
        self.apple.settings.compared = None;
    }

    /// Each synced setting changed here since iCloud last had it, handed
    /// over. Nothing before iCloud has been read once.
    pub(crate) fn hand_over_settings(&mut self, cx: &mut Context<Self>) {
        let saved = quick::saved_at();
        let state = &mut self.apple.settings;
        if state.known.is_none() || (saved.is_some() && saved == state.compared) {
            return;
        }
        state.compared = saved;
        let now = synced_settings::synced(&Preferences::load());
        let sent = synced_settings::changed(&now, state.known.as_ref().expect("read once"));
        if sent.is_empty() {
            return;
        }
        match platform::apple_service(&json!({"action":"putSettings","settings":sent})) {
            None => {}
            Some(Err(error)) => {
                // Compared again at the next poll.
                self.apple.settings.compared = None;
                self.fail(NOT_SYNCED, &error, cx);
            }
            Some(Ok(_)) => {
                if let Some(known) = &mut self.apple.settings.known {
                    known.extend(sent);
                }
            }
        }
    }

    /// Settings another device chose, shown as if chosen here: the
    /// window's look and every terminal, history, Option, the quick
    /// terminal, and Settings if it is open.
    fn show_synced(&mut self, prefs: &Preferences, cx: &mut Context<Self>) {
        platform::apply_preferences();
        self.history.lines = prefs.history_lines;
        self.apply_option_key(cx);
        let order = cordis_ui::phone::bar_order(&prefs.key_bar);
        self.chrome.update(cx, |view, _| view.phone.key_order = order);
        self.apply_terminal_appearance(prefs.terminal, cx);
        self.show_settings(cx);
    }
}
