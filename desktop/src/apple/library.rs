//! The host library and the Apple services, exchanged (Decisions/0029).
//!
//! What iCloud, a password manager and device trust brought waits in the
//! services until it is taken here and applied by the library's one
//! writer; the library as it then stands is handed back for iCloud to
//! send and for device approvals to read. Key bindings come the same way
//! into `window.json`, their one store. Every answer is checked, and a
//! failure is a dialog naming what failed.

use cordis_desktop_core::dialog::Dialog;
use cordis_desktop_core::keys::binding_slots;
use cordis_desktop_core::quick::Preferences;
use gpui::Context;
use serde_json::{Value, json};

use crate::platform::{self, DeviceKeychain, secrets};
use crate::workspace::Desktop;

const NOT_SENT: &str = "Could Not Sync Hosts";
const NOT_RELEASED: &str = "Could Not Remove Secrets from the Keychain";
const SHORTCUTS_NOT_SAVED: &str = "Could Not Save Synced Shortcuts";

/// The dialog's title for a change of `kind` that could not be applied.
fn title(kind: &str) -> &'static str {
    match kind {
        "credentials" => "Could Not Import Credentials",
        "trust" => "Could Not Save Trusted Devices",
        _ => "Could Not Apply iCloud Changes",
    }
}

impl Desktop {
    /// Takes what the services were handed, applies it, and hands the
    /// library back when it changed or `wanted` says they need it. `true`
    /// when a change was applied.
    pub(crate) fn exchange_library(&mut self, wanted: bool, cx: &mut Context<Self>) -> bool {
        let applied = match platform::apple_service(&json!({"action":"takeLibraryChanges"})) {
            None => return false,
            Some(Err(error)) => {
                self.fail(title(""), &error, cx);
                false
            }
            Some(Ok(changes)) => self.apply_library_changes(&changes, cx),
        };
        let Some(library) = self.library.as_mut() else { return applied };
        if !(applied || wanted || self.apple.pushed != Some(library.generation())) {
            return applied;
        }
        let pushed = library.view(&DeviceKeychain).and_then(|view| {
            let request =
                json!({"action":"library","view":view,"credentialService":secrets::CREDENTIALS});
            platform::apple_service(&request).unwrap_or(Ok(Value::Null))
        });
        match pushed {
            Ok(_) => self.apple.pushed = Some(library.generation()),
            Err(error) => self.fail(NOT_SENT, &error, cx),
        }
        self.report_release(cx);
        applied
    }

    fn apply_library_changes(&mut self, changes: &Value, cx: &mut Context<Self>) -> bool {
        let changes = changes.as_array().map(Vec::as_slice).unwrap_or_default();
        let Some(library) = self.library.as_mut() else {
            if let Some(change) = changes.first() {
                let kind = change["kind"].as_str().unwrap_or_default();
                self.fail(title(kind), crate::host_library::UNAVAILABLE, cx);
            }
            return false;
        };
        let mut failures: Vec<(&'static str, String)> = Vec::new();
        let mut applied = false;
        for change in changes {
            let kind = change["kind"].as_str().unwrap_or_default();
            if keeps_place(kind) && !failures.is_empty() {
                // Not saved: this device reads what failed again next time.
                continue;
            }
            match library.apply(change, &DeviceKeychain) {
                Ok(()) => applied = true,
                Err(error) => {
                    failures.push((title(change["kind"].as_str().unwrap_or_default()), error))
                }
            }
        }
        for (title, error) in failures {
            self.fail(title, &error, cx);
        }
        applied
    }

    /// Keychain items a change could not let go of, said once.
    pub(crate) fn report_release(&mut self, cx: &mut Context<Self>) {
        if let Some(problem) = self.library.as_mut().and_then(|l| l.take_release_problem()) {
            let detail = format!("{problem} Cordis tries again with the next change.");
            self.fail(NOT_RELEASED, &detail, cx);
        }
    }

    /// Shortcuts iCloud brought, kept in `window.json` before they apply.
    pub(crate) fn take_key_bindings(&mut self, cx: &mut Context<Self>) {
        let changes = match platform::apple_service(&json!({"action":"takeKeyBindingChanges"})) {
            None => return,
            Some(Err(error)) => return self.fail(SHORTCUTS_NOT_SAVED, &error, cx),
            Some(Ok(changes)) => changes,
        };
        let Some(changes) = changes.as_array().filter(|changes| !changes.is_empty()) else {
            return;
        };
        let mut overrides = self.bindings.overrides().clone();
        for change in changes {
            let Some(id) = change["id"].as_str() else { continue };
            match binding_slots(&change["bindings"]) {
                Some(slots) => overrides.insert(id.to_owned(), slots),
                None => overrides.remove(id),
            };
        }
        let mut preferences = Preferences::load();
        preferences.key_bindings = Some(overrides.clone());
        if let Err(error) = preferences.try_save() {
            return self.fail(SHORTCUTS_NOT_SAVED, &error.to_string(), cx);
        }
        self.bindings = crate::commands::Bindings::new(overrides);
        self.quick_unregistered = self.apply_global_shortcuts();
    }

    /// A dialog for a failure, unless it is the one just said: a poll that
    /// fails the same way every time says so once.
    pub(crate) fn fail(&mut self, title: &str, detail: &str, cx: &mut Context<Self>) {
        if first_time(&mut self.apple.reported, title, detail) {
            self.tell(Dialog::notice(title, detail), cx);
        }
    }
}

/// Whether `title` and `detail` differ from the failure last said, which
/// they then become.
fn first_time(reported: &mut Option<String>, title: &str, detail: &str) -> bool {
    let said = format!("{title}\n{detail}");
    if reported.as_deref() == Some(said.as_str()) {
        return false;
    }
    *reported = Some(said);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_the_poll_repeats_is_said_once_and_another_is_said_too() {
        let mut reported = None;
        assert!(first_time(&mut reported, NOT_SENT, "The keychain refused."));
        assert!(!first_time(&mut reported, NOT_SENT, "The keychain refused."));
        assert!(first_time(&mut reported, title("credentials"), "lab: Not a key."));
        assert!(first_time(&mut reported, NOT_SENT, "The keychain refused."));
    }

    #[test]
    fn each_kind_of_change_names_what_could_not_be_done() {
        assert_eq!(title("credentials"), "Could Not Import Credentials");
        assert_eq!(title("trust"), "Could Not Save Trusted Devices");
        assert_eq!(title("receive"), "Could Not Apply iCloud Changes");
    }
}

/// How far this device has read iCloud (`syncState`). Saved past a host that
/// could not be applied — its key not written while the phone was locked —
/// it would never be fetched again; a batch with a failure keeps the old place.
fn keeps_place(kind: &str) -> bool {
    kind == "syncState"
}

#[cfg(test)]
mod place_tests {
    use super::keeps_place;

    #[test]
    fn only_the_read_position_waits_on_a_failed_host() {
        assert!(keeps_place("syncState"));
        for kind in ["receive", "account", "delete"] {
            assert!(!keeps_place(kind), "{kind}");
        }
    }
}
