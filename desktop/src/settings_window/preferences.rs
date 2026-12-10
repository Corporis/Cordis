//! What Settings saves outside the library: window preferences, the
//! terminal's appearance, history, and key bindings; and the notices and
//! questions Settings shows on its own window.

use cordis_desktop_core::dialog::{Dialog, Role};
use cordis_desktop_core::quick::Preferences;
use cordis_desktop_core::settings::Section;
use cordis_desktop_core::tab_menu::Entry;
use gpui::Context;

use super::pages::{close_label, history_limit_label, last_tab_label};
use crate::platform;
use crate::workspace::Desktop;

impl Desktop {
    pub(crate) fn update_window_prefs(
        &mut self,
        change: impl FnOnce(&mut cordis_desktop_core::quick::Preferences),
        cx: &mut Context<Self>,
    ) {
        let mut prefs = cordis_desktop_core::quick::Preferences::load();
        change(&mut prefs);
        if let Err(error) = prefs.try_save() {
            self.settings_notice("Could Not Save Settings", &error.to_string(), cx);
        }
        platform::apply_preferences();
        #[cfg(windows)]
        {
            self.quick_unregistered = self.apply_global_shortcuts();
        }
    }

    /// Present a picker's choices and return the selected entry's index.
    pub(super) fn pick_from_menu(
        &mut self,
        #[cfg_attr(not(windows), allow(unused_variables))] picker: &str,
        entries: Vec<(String, bool)>,
        cx: &mut Context<Self>,
        chosen: impl FnOnce(&mut Self, usize, &mut Context<Self>) + 'static,
    ) {
        #[cfg(any(windows, target_os = "macos"))]
        let Some((settings_window, route)) =
            self.settings.as_ref().map(|settings| (settings.window, settings.route.clone()))
        else {
            return;
        };
        #[cfg(any(windows, target_os = "macos"))]
        let picker = picker.to_owned();
        let entries: Vec<Entry> = entries
            .into_iter()
            .enumerate()
            .map(|(choice, (title, checked))| Entry::Item { title, enabled: true, checked, choice })
            .collect();
        cx.spawn(async move |this, cx| {
            #[cfg(any(windows, target_os = "macos"))]
            let reply = settings_window
                .update(cx, |view, window, cx| {
                    #[cfg(windows)]
                    let anchor = crate::choice_menu::Anchor::below(view.picker_anchor(&picker)?);
                    #[cfg(target_os = "macos")]
                    let anchor = {
                        let _ = (&view, &picker);
                        crate::choice_menu::Anchor::at(window.mouse_position())
                    };
                    Some(anchor.show(&entries, window, cx))
                })
                .ok()
                .flatten();
            #[cfg(any(windows, target_os = "macos"))]
            let selection = match reply {
                Some(reply) => reply.await.ok(),
                None => None,
            };
            #[cfg(not(any(windows, target_os = "macos")))]
            let selection = platform::menu(&entries);
            let Some(index) = selection else { return };
            let _ = this.update(cx, |this, cx| {
                #[cfg(any(windows, target_os = "macos"))]
                if this.settings.as_ref().is_none_or(|settings| {
                    settings.window != settings_window || settings.route != route
                }) {
                    return;
                }
                chosen(this, index, cx);
            });
        })
        .detach();
    }

    pub(super) fn pick_terminal_appearance(&mut self, id: &str, cx: &mut Context<Self>) {
        use cordis_desktop_core::appearance_menu::{self, FACE, WIDE_FACE};
        let faces =
            if [FACE, WIDE_FACE].contains(&id) { crate::pane::font_faces() } else { Vec::new() };
        let Some(mut choices) = appearance_menu::entries(id, &Preferences::load(), &faces) else {
            return;
        };
        // No glass here: Frosted Glass is not a theme to choose.
        if !crate::platform::GLASS {
            use cordis_desktop_core::appearance::Theme;
            choices
                .retain(|(_, choice, _)| *choice != appearance_menu::Choice::Theme(Theme::Frosted));
        }
        let entries = choices.iter().map(|(name, _, checked)| (name.clone(), *checked)).collect();
        self.pick_from_menu(id, entries, cx, move |this, index, cx| {
            let Some((_, chosen, _)) = choices.get(index) else { return };
            this.change_appearance(|prefs| appearance_menu::apply(chosen.clone(), prefs), cx);
        });
    }

    /// A stepper on Appearance: the next of its menu's choices toward `up`
    /// from the value set — the nearest, when that value is between two.
    pub(super) fn step_terminal_appearance(&mut self, id: &str, up: bool, cx: &mut Context<Self>) {
        use cordis_desktop_core::appearance_menu;
        let prefs = Preferences::load();
        let Some(choices) = appearance_menu::entries(id, &prefs, &[]) else { return };
        let numbers: Vec<Option<u32>> =
            choices.iter().map(|(name, ..)| leading_number(name)).collect();
        let current = choices
            .iter()
            .position(|(_, _, checked)| *checked)
            .and_then(|at| numbers[at])
            .or_else(|| appearance_menu::current_number(id, &prefs));
        let Some(current) = current else { return };
        let next = if up {
            numbers.iter().position(|n| n.is_some_and(|n| n > current))
        } else {
            numbers.iter().rposition(|n| n.is_some_and(|n| n < current))
        };
        let Some((_, chosen, _)) = next.and_then(|at| choices.get(at)) else { return };
        let chosen = chosen.clone();
        self.change_appearance(|prefs| appearance_menu::apply(chosen, prefs), cx);
    }

    /// Make Text Bigger or Smaller by a point, or back to the default size,
    /// as Settings ▸ Appearance ▸ Font Size would set it: every terminal.
    /// A trackpad's pinch comes here too.
    pub(crate) fn step_text_size(&mut self, step: Option<i8>, cx: &mut Context<Self>) {
        let current = Preferences::load().terminal.font_points;
        let next = cordis_desktop_core::appearance_menu::stepped_font_points(current, step);
        if next != current {
            self.change_appearance(|prefs| prefs.terminal.font_points = next, cx);
        }
    }

    pub(super) fn set_terminal_percentage(&mut self, id: &str, value: u8, cx: &mut Context<Self>) {
        use cordis_desktop_core::appearance::Theme;
        use cordis_desktop_core::appearance_menu::{self, Choice, OPACITY};
        if id == OPACITY {
            self.change_appearance(
                |prefs| {
                    if prefs.terminal.theme == Theme::Frosted {
                        appearance_menu::apply(Choice::Opacity(value), prefs);
                    }
                },
                cx,
            );
        }
    }

    /// Saves an Appearance change and shows it: the window, every terminal,
    /// and the page.
    fn change_appearance(&mut self, change: impl FnOnce(&mut Preferences), cx: &mut Context<Self>) {
        let mut prefs = Preferences::load();
        change(&mut prefs);
        if let Err(error) = prefs.try_save() {
            self.settings_notice("Could Not Save Settings", &error.to_string(), cx);
        }
        platform::apply_preferences();
        self.apply_terminal_appearance(prefs.terminal, cx);
        self.show_settings(cx);
    }

    /// Import Font: a TrueType or OpenType file, kept here and chosen.
    pub(super) fn import_terminal_font(&mut self, cx: &mut Context<Self>) {
        let start = cordis_desktop_core::home::folder().unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let Some(path) = platform::choose_file(&start) else { return };
            let _ = this.update(cx, |this, cx| match crate::pane::import_font(&path) {
                Ok(face) => this.change_appearance(|prefs| prefs.fonts.primary = face.id, cx),
                Err(error) => this.settings_notice("Font Import Failed", &error, cx),
            });
        })
        .detach();
    }

    pub(super) fn pick_history_lines(&mut self, cx: &mut Context<Self>) {
        let choices = [Some(1_000), Some(10_000), Some(100_000), None];
        let entries = choices
            .iter()
            .map(|lines| (history_limit_label(*lines), *lines == self.history.lines))
            .collect();
        self.pick_from_menu("history-lines", entries, cx, move |this, index, cx| {
            let Some(lines) = choices.get(index).copied() else { return };
            let mut prefs = Preferences::load();
            prefs.history_lines = lines;
            match prefs.try_save() {
                Ok(()) => this.history.lines = lines,
                Err(error) => this.history.report_problem(error.to_string()),
            }
            this.show_settings(cx);
        });
    }

    #[cfg(windows)]
    pub(super) fn pick_local_shell(&mut self, cx: &mut Context<Self>) {
        use cordis_desktop_core::windows_shell::LocalShell;

        let current = Preferences::load().local_shell;
        let choices: Vec<_> =
            LocalShell::ALL.into_iter().filter(|shell| shell.available()).collect();
        let entries =
            choices.iter().map(|shell| (shell.label().into(), *shell == current)).collect();
        self.pick_from_menu(
            cordis_desktop_core::windows_shell::PICKER,
            entries,
            cx,
            move |this, chosen, cx| {
                this.update_window_prefs(|prefs| prefs.local_shell = choices[chosen], cx);
                this.show_settings(cx);
            },
        );
    }

    pub(super) fn pick_last_tab(&mut self, cx: &mut Context<Self>) {
        let current = Preferences::load().quit_after_last_tab;
        let choices = [false, true];
        let entries =
            choices.iter().map(|quit| (last_tab_label(*quit).into(), *quit == current)).collect();
        self.pick_from_menu("last-tab", entries, cx, move |this, chosen, cx| {
            this.update_window_prefs(|prefs| prefs.quit_after_last_tab = choices[chosen], cx);
            this.show_settings(cx);
        });
    }

    pub(super) fn pick_option_key(&mut self, cx: &mut Context<Self>) {
        use cordis_desktop_core::option_key::{OptionKey, PICKER};
        let current = Preferences::load().option_key;
        let choices = OptionKey::ALL;
        let entries = choices.iter().map(|key| (key.label().into(), *key == current)).collect();
        self.pick_from_menu(PICKER, entries, cx, move |this, chosen, cx| {
            this.update_window_prefs(|prefs| prefs.option_key = choices[chosen], cx);
            this.apply_option_key(cx);
            this.show_settings(cx);
        });
    }

    pub(super) fn pick_close_window(&mut self, cx: &mut Context<Self>) {
        use cordis_desktop_core::quick::CloseWindow;
        let current = cordis_desktop_core::quick::Preferences::load().close;
        let choices = [CloseWindow::Hide, CloseWindow::Quit];
        let entries =
            choices.iter().map(|close| (close_label(*close).into(), *close == current)).collect();
        self.pick_from_menu("close-window", entries, cx, move |this, chosen, cx| {
            this.update_window_prefs(|prefs| prefs.close = choices[chosen], cx);
            this.show_settings(cx);
        });
    }

    /// `values` as `id`'s two shortcuts, checked against every other
    /// command's and the system's.
    pub(super) fn edit_shortcut(
        &self,
        id: &str,
        values: &[String],
    ) -> Result<crate::commands::Overrides, String> {
        let plugins = self.plugin_shortcuts();
        if let Some(shortcut) = plugins.iter().find(|shortcut| shortcut.id == id) {
            let slots = self.bindings.parse_slots(values)?;
            let global = self.bindings.global();
            for binding in slots.iter().flatten() {
                if global
                    .iter()
                    .flatten()
                    .any(|existing| self.bindings.same_chord(existing, binding))
                {
                    return Err(format!("{} already opens the Quick Terminal.", binding.symbols()));
                }
                if let Some(other) = plugins.iter().filter(|other| other.id != id).find(|other| {
                    self.bindings
                        .assigned(&other.id, other.defaults.clone())
                        .iter()
                        .flatten()
                        .any(|existing| self.bindings.same_chord(existing, binding))
                }) {
                    return Err(format!(
                        "{} is already used for {}.",
                        binding.symbols(),
                        other.title
                    ));
                }
            }
            return Ok(self.bindings.replace(id, slots, shortcut.defaults.clone()));
        }
        let overrides = self.bindings.editing(id, values)?;
        if id == "quickTerminal" {
            let global = crate::commands::Bindings::new(overrides.clone()).global();
            for binding in global.iter().flatten() {
                if !platform::quick_key_supported(binding) {
                    return Err("macOS doesn’t allow that shortcut to work from other apps.".into());
                }
                if let Some(plugin) = plugins.iter().find(|shortcut| {
                    self.bindings
                        .assigned(&shortcut.id, shortcut.defaults.clone())
                        .iter()
                        .flatten()
                        .any(|existing| self.bindings.same_chord(existing, binding))
                }) {
                    return Err(format!(
                        "{} is already used for {}.",
                        binding.symbols(),
                        plugin.title
                    ));
                }
            }
        }
        Ok(overrides)
    }

    pub(super) fn save_bindings(
        &mut self,
        overrides: crate::commands::Overrides,
        cx: &mut Context<Self>,
    ) {
        // `window.json` is the one store: a shortcut it did not keep is not
        // set, and iCloud is only told of one that was.
        let mut prefs = Preferences::load();
        prefs.key_bindings = Some(overrides.clone());
        match prefs.try_save() {
            Ok(()) => {
                if let Err(error) = self.sync_apple_bindings(self.bindings.overrides(), &overrides)
                {
                    self.settings_notice("Could Not Sync Shortcut", &error, cx);
                }
                self.bindings = crate::commands::Bindings::for_app(overrides, cx);
                let was = self.quick_unregistered;
                self.quick_unregistered = self.apply_global_shortcuts();
                self.show_settings(cx);
                // Said once, when it is set; General keeps saying it after.
                let unregistered = self.unregistered_shortcuts();
                if self.quick_unregistered != was && !unregistered.is_empty() {
                    self.settings_notice(
                        "Could Not Register Shortcut",
                        &format!("{unregistered} may belong to another app."),
                        cx,
                    );
                }
            }
            Err(error) => self.settings_notice("Could Not Save Shortcut", &error.to_string(), cx),
        }
    }

    /// The quick terminal's chords the system did not register, as labels.
    pub(super) fn unregistered_shortcuts(&self) -> String {
        let labels: Vec<String> = self
            .bindings
            .global()
            .into_iter()
            .zip(self.quick_unregistered)
            .filter_map(|(chord, failed)| chord.filter(|_| failed).map(|chord| chord.symbols()))
            .collect();
        labels.join(", ")
    }

    pub(crate) fn refresh_apple_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings.as_ref().is_some_and(|settings| {
            settings.route.top().is_none()
                && matches!(settings.route.section, Section::Identities | Section::KeyBindings)
        }) {
            self.show_settings(cx);
        }
    }

    pub(crate) fn ask_settings(
        &self,
        dialog: &Dialog,
        cx: &mut Context<Self>,
    ) -> Option<tokio::sync::oneshot::Receiver<Option<cordis_desktop_core::dialog::Reply>>> {
        self.settings.as_ref()?.window.update(cx, |_, window, _| platform::ask(window, dialog)).ok()
    }

    /// Asks `title` with one destructive `verb`, on the Settings window, and
    /// runs `then` only when the person agrees; their *no* ends quietly.
    pub(super) fn confirm_in_settings(
        &self,
        title: String,
        verb: &str,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let dialog = Dialog::confirm(title, None, verb, Role::Destructive, Vec::new());
        let Some(reply) = self.ask_settings(&dialog, cx) else { return };
        cx.spawn(async move |this, cx| {
            if !reply.await.ok().flatten().is_some_and(|reply| dialog.affirms(&reply)) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                then(this, cx);
                this.show_settings(cx);
            });
        })
        .detach();
    }

    pub(crate) fn settings_notice(&self, title: &str, message: &str, cx: &mut Context<Self>) {
        if let Some(settings) = &self.settings {
            let _ = settings.window.update(cx, |_, window, _| {
                self.notice(title, message, window);
            });
        }
    }
}

/// The number a menu entry starts with: `13 pt`, `50%`.
fn leading_number(name: &str) -> Option<u32> {
    let digits: String = name.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

#[cfg(test)]
mod steps {
    use super::leading_number;

    #[test]
    fn a_step_reads_the_number_its_entry_starts_with() {
        assert_eq!(leading_number("13 pt"), Some(13));
        assert_eq!(leading_number("50%"), Some(50));
        assert_eq!(leading_number("System Default"), None);
    }
}
