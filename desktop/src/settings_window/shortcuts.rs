//! What Settings ▸ Key Bindings does: a slot listens for the next chord
//! pressed (`KeyBindingRecorder`), Escape stops it and Delete empties it;
//! a command's shortcuts are cleared or put back to its defaults; and the
//! list is searched and grouped.

use cordis_desktop_core::keys::KeyBinding;
use cordis_ui::SettingsEvent;
use gpui::{Context, Keystroke};

use super::pages::{KeyEntry, KeysForm, key_bindings_page, keys};
use crate::commands::{Overrides, group_of, key_binding};
use crate::workspace::Desktop;

const NEEDS_MODIFIER: &str = if cfg!(windows) {
    "Use Ctrl, Alt or Win with that key, or a function key."
} else {
    "Use Command, Option or Control with that key, or a function key."
};

impl Desktop {
    /// Every command and plugin shortcut, as the page lists them.
    pub(super) fn key_entries(&self) -> Vec<KeyEntry> {
        let overrides = self.bindings.overrides();
        let builtin = self.bindings.settings().map(|(id, title, slots)| KeyEntry {
            id: id.into(),
            title: title.into(),
            group: group_of(id).into(),
            slots,
            modified: overrides.contains_key(id),
        });
        let plugins = self.plugin_shortcuts().into_iter().map(|shortcut| KeyEntry {
            slots: self.bindings.assigned(&shortcut.id, shortcut.defaults),
            modified: overrides.contains_key(&shortcut.id),
            group: "Plugin Shortcuts".into(),
            id: shortcut.id,
            title: shortcut.title,
        });
        builtin.chain(plugins).collect()
    }

    pub(super) fn keys_page(&self) -> cordis_ui::Page {
        let form = self.settings.as_ref().map(|settings| settings.keys.clone()).unwrap_or_default();
        key_bindings_page(&self.key_entries(), &form)
    }

    fn keys_form(&mut self) -> Option<&mut KeysForm> {
        self.settings.as_mut().map(|settings| &mut settings.keys)
    }

    /// The page's own events. `true` when it was one of them.
    pub(super) fn key_bindings_event(
        &mut self,
        event: &SettingsEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        match event {
            SettingsEvent::Changed(id, text) if id == keys::SEARCH => {
                if let Some(form) = self.keys_form() {
                    form.query = text.clone();
                }
            }
            SettingsEvent::Toggled(id, on) if id == keys::GROUPED => {
                if let Some(form) = self.keys_form() {
                    form.ungrouped = !on;
                }
            }
            SettingsEvent::Action(id) => self.key_action(id, cx),
            _ => return false,
        }
        self.show_settings(cx);
        true
    }

    /// A key of the phone's bar a place earlier or later, kept and shown.
    fn move_bar_key(&mut self, name: &str, earlier: bool, cx: &mut Context<Self>) {
        use cordis_ui::phone::{bar_moved, bar_order};
        let order = bar_order(&cordis_desktop_core::quick::Preferences::load().key_bar);
        let Some(key) = order.iter().copied().find(|key| key.name() == name) else { return };
        let moved = bar_moved(&order, key, earlier);
        let names: Vec<String> = moved.iter().map(|key| key.name().to_owned()).collect();
        self.update_window_prefs(|prefs| prefs.key_bar = names, cx);
        self.chrome.update(cx, |view, cx| {
            view.phone.key_order = moved;
            cx.notify();
        });
    }

    fn key_action(&mut self, id: &str, cx: &mut Context<Self>) {
        let bar = [(keys::BAR_EARLIER, true), (keys::BAR_LATER, false)]
            .into_iter()
            .find_map(|(prefix, earlier)| id.strip_prefix(prefix).map(|name| (name, earlier)));
        if let Some((name, earlier)) = bar {
            return self.move_bar_key(name, earlier, cx);
        }
        if let Some(rest) = id.strip_prefix(keys::RECORD)
            && let Some((slot, command)) = rest.split_once(':')
            && let Ok(slot) = slot.parse::<usize>()
        {
            self.start_recording(command, slot.min(1), cx);
        } else if let Some(command) = id.strip_prefix(keys::CLEAR) {
            self.stop_recording();
            self.apply_slots(command, [None, None], cx);
        } else if let Some(command) = id.strip_prefix(keys::RESET) {
            self.stop_recording();
            let mut overrides: Overrides = self.bindings.overrides().clone();
            overrides.remove(command);
            self.save_bindings(overrides, cx);
        }
    }

    /// The slot listens: the next chord pressed in any window is the
    /// shortcut, and goes no further — not to a menu, not to a terminal.
    /// Closing Settings stops it: a key pressed after is the workspace's.
    fn start_recording(&mut self, command: &str, slot: usize, cx: &mut Context<Self>) {
        let Some(window) = self.settings.as_ref().map(|settings| settings.window) else { return };
        let window = gpui::AnyWindowHandle::from(window).window_id();
        let desktop = cx.entity().downgrade();
        let listener = cx.intercept_keystrokes(move |event, _, cx| {
            let open = cx.windows().iter().any(|handle| handle.window_id() == window);
            if open {
                cx.stop_propagation();
            }
            let keystroke = event.keystroke.clone();
            let _ = desktop.update(cx, |this, cx| match open {
                true => this.recorded(&keystroke, cx),
                false => this.stop_recording(),
            });
        });
        let Some(settings) = self.settings.as_mut() else { return };
        settings.keys.recording = Some((command.to_owned(), slot));
        settings.keys.problem = None;
        settings.recorder = Some(listener);
    }

    pub(super) fn stop_recording(&mut self) {
        if let Some(settings) = self.settings.as_mut() {
            settings.recorder = None;
            settings.keys.recording = None;
        }
    }

    fn recorded(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let Some((command, slot)) = self.keys_form().and_then(|form| form.recording.clone()) else {
            return;
        };
        let plain = !keystroke.modifiers.modified();
        let chord = match keystroke.key.as_str() {
            "escape" if plain => None,
            "backspace" | "delete" if plain => Some(None),
            _ => {
                let chord = key_binding(keystroke);
                if !chord.valid() {
                    if let Some(form) = self.keys_form() {
                        form.problem = Some(NEEDS_MODIFIER.into());
                    }
                    return self.show_settings(cx);
                }
                Some(Some(chord))
            }
        };
        self.stop_recording();
        if let Some(chord) = chord
            && let Some(mut slots) = self.slots_of(&command)
        {
            slots[slot] = chord;
            self.apply_slots(&command, slots, cx);
        }
        self.show_settings(cx);
    }

    /// `command`'s two shortcuts now, a plugin's included.
    fn slots_of(&self, command: &str) -> Option<[Option<KeyBinding>; 2]> {
        self.key_entries().into_iter().find(|entry| entry.id == command).map(|entry| entry.slots)
    }

    /// Checked as typing them used to be, kept, or the reason shown on the page.
    fn apply_slots(
        &mut self,
        command: &str,
        slots: [Option<KeyBinding>; 2],
        cx: &mut Context<Self>,
    ) {
        let values: Vec<String> = slots
            .iter()
            .map(|slot| slot.as_ref().map(KeyBinding::label).unwrap_or_default())
            .collect();
        match self.edit_shortcut(command, &values) {
            Ok(overrides) => {
                if let Some(form) = self.keys_form() {
                    form.problem = None;
                }
                self.save_bindings(overrides, cx);
            }
            Err(problem) => {
                if let Some(form) = self.keys_form() {
                    form.problem = Some(problem);
                }
                self.show_settings(cx);
            }
        }
    }
}
