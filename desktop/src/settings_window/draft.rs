//! A host being edited: a new one until Add, or a saved one whose page
//! saves each change a moment after it is made — and the host-level
//! confirmations around it.

use gpui::Context;
use tether_desktop_core::dialog::{Dialog, Role};
use tether_desktop_core::known_hosts;
use tether_desktop_core::library::{HostEdit, KeyChoice};
use tether_desktop_core::settings::{Page as Route_, Route};

use crate::platform::{self, DeviceKeychain, secrets};
use crate::workspace::Desktop;

/// `ConfirmationPolicy`, as the editor's picker names each.
pub(super) const CONFIRMATIONS: [(&str, &str); 3] = [
    ("automatic", "Automatic"),
    ("confirmAuthentication", "Before Authentication"),
    ("confirmConnection", "Every Connection"),
];
const EVERY_CONNECTION: usize = 2;
const DEFAULT_PORT: u16 = 22;
/// How long a saved host's page waits after the last change before saving it.
const SAVE_AFTER: std::time::Duration = std::time::Duration::from_millis(600);

/// A host being edited: what `HostEditor` holds until Save.
pub(crate) struct Draft {
    pub(super) edit: HostEdit,
    pub(super) port: String,
    pub(super) password: String,
    pub(crate) key: bool,
    /// A key chosen here, written to the keychain only on Save.
    pub(super) picked: Option<String>,
    pub(super) problem: Option<String>,
    pub(super) new: bool,
    /// The person typed in the password field or changed how the host logs
    /// in. Until then Save leaves the saved password alone.
    secret_touched: bool,
    /// Which draft this is. Part of the page's key, so a draft that takes
    /// another's place under the same route starts its fields again.
    pub(super) serial: u64,
    /// Changed here and not saved yet.
    pub(super) dirty: bool,
    /// Bumped when the saved host changed under the page — a tunnel set up,
    /// a key made, iCloud — so its fields start again from what is saved.
    pub(super) revision: u64,
    /// Which pending save is the latest: an earlier one finds it moved on.
    generation: u64,
}

/// The next [`Draft::serial`].
fn next_draft() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The port a field's text names: an empty one is 22, and one that is not
/// a port is none — not 22.
fn port_of(text: &str) -> Option<u16> {
    let text = text.trim();
    if text.is_empty() {
        return Some(DEFAULT_PORT);
    }
    let digits = text.bytes().all(|byte| byte.is_ascii_digit());
    text.parse().ok().filter(|port| digits && *port != 0)
}

/// `ConfirmationPolicy` as the library reads it (`hosts::read`): unset is
/// Automatic, and a value it does not know asks at every connection.
pub(super) fn confirmation_choice(raw: Option<&str>) -> usize {
    match raw {
        None => 0,
        Some(raw) => {
            CONFIRMATIONS.iter().position(|(known, _)| *known == raw).unwrap_or(EVERY_CONNECTION)
        }
    }
}

/// `key` names a key to log in with: one in the keychain, a file, or the
/// keys `ssh` itself would try.
fn has_key(key: &KeyChoice) -> bool {
    matches!(key, KeyChoice::Keychain(_) | KeyChoice::Default)
        || matches!(key, KeyChoice::File(path) if !path.trim().is_empty())
}

/// What a host's page shows of `edit`: when this differs, its fields start again.
fn shown(edit: &HostEdit) -> impl PartialEq + use<> {
    (
        edit.label.clone(),
        edit.hostname.clone(),
        edit.username.clone(),
        edit.port,
        edit.tunnel.clone(),
        edit.identity.clone(),
        edit.otp_prompt.clone(),
        edit.jumps.clone(),
        edit.method,
        format!("{:?}", edit.key),
    )
}

impl Draft {
    pub(crate) fn blank() -> Self {
        Self {
            edit: HostEdit {
                id: None,
                original: None,
                label: String::new(),
                hostname: String::new(),
                username: String::new(),
                port: DEFAULT_PORT,
                key: KeyChoice::None,
                password: None,
                identity: None,
                confirmation: None,
                otp_prompt: None,
                method: Some(tether_desktop_core::hosts::ConnectionMethod::Direct),
                jumps: None,
                tunnel: None,
            },
            port: DEFAULT_PORT.to_string(),
            password: String::new(),
            key: false,
            picked: None,
            problem: None,
            new: true,
            secret_touched: false,
            serial: next_draft(),
            dirty: false,
            revision: 0,
            generation: 0,
        }
    }

    /// `HostEditor.init`: key authentication when a key is configured.
    pub(crate) fn of(edit: HostEdit, password: String) -> Self {
        let key = has_key(&edit.key);
        Self {
            port: edit.port.to_string(),
            edit,
            password,
            key,
            picked: None,
            problem: None,
            new: false,
            secret_touched: false,
            serial: next_draft(),
            dirty: false,
            revision: 0,
            generation: 0,
        }
    }

    /// `HostEditor.onChange(of: authentication)`.
    pub(super) fn choose_key(&mut self, key: bool) {
        self.secret_touched |= self.key != key;
        self.key = key;
        if key {
            self.password.clear();
        } else {
            self.picked = None;
            self.edit.key = KeyChoice::None;
        }
    }

    /// What Save does with the saved password: `None` leaves it, an empty
    /// one lets go of it. Only what the person did here changes it — a
    /// field that opened empty because the keychain could not be read is
    /// not a wish to forget.
    fn password_to_save(&self) -> Option<String> {
        self.secret_touched.then(|| if self.key { String::new() } else { self.password.clone() })
    }

    pub(super) fn can_save(&self) -> bool {
        self.missing().is_none() && self.key_missing().is_none()
    }

    /// What keeps the connection from being saved, said as what to do.
    pub(super) fn missing(&self) -> Option<&'static str> {
        let blank = |text: &str| text.trim_matches([' ', '\t']).is_empty();
        let tunnel = self.edit.method == Some(tether_desktop_core::hosts::ConnectionMethod::Tunnel);
        if tunnel
            && !super::tunnel::valid_hostname(
                self.edit.tunnel.as_deref().unwrap_or_default().trim(),
            )
        {
            Some("Enter the published SSH tunnel hostname.")
        } else if !tunnel && blank(&self.edit.hostname) {
            Some("Enter the host’s address.")
        } else if blank(&self.edit.username) {
            Some("Enter the user to sign in as.")
        } else if port_of(&self.port).is_none() {
            Some("The port is a number from 1 to 65535.")
        } else {
            None
        }
    }

    /// Signing in with a key, and none chosen.
    pub(super) fn key_missing(&self) -> Option<&'static str> {
        (self.key && !has_key(&self.edit.key) && self.picked.is_none())
            .then_some("Choose a key file, or create a key.")
    }

    /// `fresh` as saved, under a page that has nothing unsaved: what it
    /// shows follows, and the fields start again only when that changed.
    fn follow(&mut self, fresh: HostEdit) {
        if shown(&fresh) != shown(&self.edit) {
            self.revision += 1;
            self.port = fresh.port.to_string();
            self.key = has_key(&fresh.key);
        }
        self.edit = fresh;
    }
}

impl Desktop {
    /// What the editor on top of `route` starts from: the host as saved,
    /// with its saved password, or a blank one.
    pub(super) fn draft_for(&self, route: &Route) -> Option<Draft> {
        match route.top()? {
            Route_::NewHost => Some(Draft::blank()),
            Route_::NewTunnelHost => {
                let mut draft = Draft::blank();
                draft.edit.method = Some(tether_desktop_core::hosts::ConnectionMethod::Tunnel);
                Some(draft)
            }
            Route_::Host(id) => {
                let library = self.library.as_ref()?;
                let saved = library
                    .hosts()
                    .into_iter()
                    .find(|h| &h.id == id)
                    .map_or(Ok(None), |h| crate::connect::read_password(&h));
                // A keychain that could not be read is said, not shown as no password.
                let (saved, problem) = match saved {
                    Ok(saved) => (saved.unwrap_or_default(), None),
                    Err(error) => {
                        (String::new(), Some(format!("Could not read the saved password. {error}")))
                    }
                };
                Some(Draft { problem, ..Draft::of(library.edit_of(id)?, saved) })
            }
            Route_::Authorize(_) | Route_::Cloudflare => None,
        }
    }

    /// A change on a saved host's page: saved a moment after the last one,
    /// so typing is not a save per key.
    pub(super) fn draft_changed(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.draft_mut() else { return };
        if draft.new {
            return;
        }
        draft.dirty = true;
        draft.generation += 1;
        let generation = draft.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                if this.draft_mut().is_some_and(|draft| draft.generation == generation) {
                    this.flush_draft(cx);
                }
            });
        })
        .detach();
    }

    /// Saves what a saved host's page holds unsaved, when it can be.
    pub(super) fn flush_draft(&mut self, cx: &mut Context<Self>) {
        if self.draft_mut().is_some_and(|draft| !draft.new && draft.dirty && draft.can_save()) {
            self.commit_draft(false, cx);
        }
    }

    /// The host's page follows the library when it holds nothing unsaved.
    pub(super) fn follow_library(&mut self) {
        let Some(Route_::Host(id)) = self.settings.as_ref().and_then(|s| s.route.top()).cloned()
        else {
            return;
        };
        let Some(fresh) = self.library.as_ref().and_then(|library| library.edit_of(&id)) else {
            return;
        };
        if let Some(draft) = self.draft_mut().filter(|draft| !draft.dirty) {
            draft.follow(fresh);
        }
    }

    pub(super) fn draft_mut(&mut self) -> Option<&mut Draft> {
        self.settings.as_mut().and_then(|s| s.draft.as_mut())
    }

    pub(super) fn settings_push(&mut self, page: Route_, draft: Option<Draft>) {
        if let Some(settings) = &mut self.settings {
            settings.route = settings.route.pushed(page);
            settings.draft = draft;
            settings.host_form = super::identity::HostForm::default();
        }
    }

    /// Back: what the page holds is saved first, and a host's page that
    /// comes back to the top starts from the host as saved.
    pub(super) fn settings_pop(&mut self, cx: &mut Context<Self>) {
        self.flush_draft(cx);
        let Some(route) = self.settings.as_ref().map(|settings| settings.route.popped()) else {
            return;
        };
        let draft = self.draft_for(&route);
        if let Some(settings) = &mut self.settings {
            settings.route = route;
            settings.draft = draft;
            settings.adopting = None;
            settings.host_form = super::identity::HostForm::default();
        }
    }

    pub(super) fn edit_draft(&mut self, field: &str, text: String) {
        let Some(draft) = self.draft_mut() else { return };
        let edit = &mut draft.edit;
        match field {
            "address" => edit.hostname = text,
            "label" => edit.label = text,
            // An empty port is 22. One that is not a port keeps Save off (`can_save`).
            "port" => {
                edit.port = port_of(&text).unwrap_or(DEFAULT_PORT);
                draft.port = text;
            }
            "identity" => edit.identity = Some(text),
            "otp" => edit.otp_prompt = Some(text),
            "username" => edit.username = text,
            "tunnel" => edit.tunnel = Some(text),
            "password" => {
                draft.password = text;
                draft.secret_touched = true;
            }
            _ => {}
        }
    }

    /// `HostEditor.adoptKey`: the key itself is kept, not the path.
    pub(super) fn pick_key(&mut self, cx: &mut Context<Self>) {
        let start = dirs::home_dir().map(|home| home.join(".ssh")).unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let Some(path) = platform::choose_file(&start) else { return };
            let read = std::fs::read_to_string(&path).map_err(|error| error.to_string());
            let _ = this.update(cx, |this, cx| {
                if let Some(draft) = this.draft_mut() {
                    match read {
                        Ok(pem) => {
                            draft.picked = Some(pem);
                            draft.problem = None;
                        }
                        Err(error) => draft.problem = Some(error),
                    }
                }
                this.draft_changed(cx);
                this.show_settings(cx);
            });
        })
        .detach();
    }

    pub(super) fn pick_connection_method(&mut self, cx: &mut Context<Self>) {
        use tether_desktop_core::hosts::ConnectionMethod;
        let current = self.draft_mut().and_then(|draft| draft.edit.method);
        let entries = ConnectionMethod::ALL
            .iter()
            .map(|method| (method.label().to_owned(), current == Some(*method)))
            .collect();
        self.pick_from_menu(entries, cx, |this, chosen, cx| {
            if let Some(draft) = this.draft_mut() {
                draft.edit.method = Some(ConnectionMethod::ALL[chosen]);
            }
            this.draft_changed(cx);
            this.show_settings(cx);
        });
    }

    pub(super) fn pick_confirmation(&mut self, cx: &mut Context<Self>) {
        let current = self.draft_mut().and_then(|d| d.edit.confirmation.clone());
        let entries = CONFIRMATIONS
            .iter()
            .enumerate()
            .map(|(choice, (_, name))| {
                ((*name).into(), confirmation_choice(current.as_deref()) == choice)
            })
            .collect();
        self.pick_from_menu(entries, cx, |this, chosen, cx| {
            if let Some(draft) = this.draft_mut() {
                draft.edit.confirmation = Some(CONFIRMATIONS[chosen].0.into());
            }
            this.draft_changed(cx);
            this.show_settings(cx);
        });
    }

    /// The Jump Host menu: None, or one of the other remote hosts. A chain
    /// of several comes from `~/.ssh/config`; choosing here replaces it.
    pub(super) fn pick_jump(&mut self, cx: &mut Context<Self>) {
        let hosts = self.library.as_ref().map(|l| l.hosts()).unwrap_or_default();
        let Some(edit) = self.draft_mut().map(|draft| draft.edit.clone()) else { return };
        let current = edit.jumps.clone().unwrap_or_default();
        let choices: Vec<(String, String)> = super::pages::jump_choices(&edit, &hosts)
            .into_iter()
            .map(|host| (host.id.clone(), host.display_name()))
            .collect();
        let entries = std::iter::once(("None".to_owned(), current.is_empty()))
            .chain(choices.iter().map(|(id, name)| (name.clone(), current == [id.clone()])))
            .collect();
        self.pick_from_menu(entries, cx, move |this, chosen, cx| {
            if let Some(draft) = this.draft_mut() {
                draft.edit.jumps = Some(match chosen.checked_sub(1) {
                    Some(index) => {
                        choices.get(index).map(|(id, _)| vec![id.clone()]).unwrap_or_default()
                    }
                    None => Vec::new(),
                });
            }
            this.draft_changed(cx);
            this.show_settings(cx);
        });
    }

    /// `HostEditor.commit`: Add on a new host's page, which then closes.
    pub(super) fn save_draft(&mut self, cx: &mut Context<Self>) {
        self.commit_draft(true, cx);
    }

    /// Saves the draft. `close` goes back to the list once saved; otherwise
    /// the page stays, holding the host as saved.
    fn commit_draft(&mut self, close: bool, cx: &mut Context<Self>) {
        let Some(draft) = self.draft_mut() else { return };
        if !draft.can_save() {
            return;
        }
        let mut edit = draft.edit.clone();
        let default_keys = edit
            .original
            .as_ref()
            .and_then(|(_, b)| b.as_ref())
            .is_some_and(|b| b["defaultKeys"].as_bool() == Some(true));
        if !draft.key {
            // A host that logs in as `ssh` does keeps doing so.
            edit.key = if default_keys { KeyChoice::Default } else { KeyChoice::None };
        }
        if edit.label.trim_matches([' ', '\t']).is_empty() {
            edit.label = edit.default_name().to_owned();
        }
        edit.password = draft.password_to_save();
        let mut written = None;
        if let (true, Some(pem)) = (draft.key, draft.picked.clone()) {
            let id = tether_desktop_core::library::new_id();
            let label = format!("Tether — credential@{}", edit.label);
            if let Err(error) = secrets::write(secrets::CREDENTIALS, &id, &label, &pem) {
                draft.problem = Some(error);
                self.show_settings(cx);
                return;
            }
            edit.key = KeyChoice::Keychain(id.clone());
            written = Some(id);
        }
        let saved = match self.library.as_mut() {
            Some(library) => library.save(&edit, &DeviceKeychain),
            None => Err("Identity database unavailable.".into()),
        };
        match saved {
            Ok(id) => {
                self.adopted(&id, &edit, cx);
                self.reconcile_config();
                self.refresh_hosts(cx);
                if close {
                    self.settings_pop(cx);
                } else {
                    let fresh = self.library.as_ref().and_then(|library| library.edit_of(&id));
                    if let (Some(draft), Some(fresh)) = (self.draft_mut(), fresh) {
                        draft.picked = None;
                        draft.secret_touched = false;
                        draft.dirty = false;
                        draft.problem = None;
                        draft.follow(fresh);
                    }
                }
            }
            Err(error) => {
                // Not saved, so nothing points at it. The keychain's reason
                // names the item, never what it holds.
                let leftover = written
                    .and_then(|id| secrets::forget(secrets::CREDENTIALS, &id).err())
                    .map(|forget| format!(" The key was kept in the keychain: {forget}"));
                if let Some(draft) = self.draft_mut() {
                    // Kept as typed, and unsaved: the next change, or leaving, tries again.
                    draft.problem = Some(error + leftover.as_deref().unwrap_or(""));
                }
            }
        }
        self.show_settings(cx);
    }

    /// "Delete <name>?" with Delete, on the Settings window.
    pub(super) fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = &self.settings else { return };
        let Some(Route_::Host(id)) = settings.route.top().cloned() else { return };
        let name = self
            .library
            .as_ref()
            .and_then(|l| l.hosts().into_iter().find(|h| h.id == id))
            .map_or_else(|| "Host".to_owned(), |h| h.label);
        let dialog = Dialog::confirm(
            format!("Delete {name}?"),
            Some("Its key, password and two-factor secret are removed from every device.".into()),
            "Delete",
            Role::Destructive,
            Vec::new(),
        );
        let Ok(reply) = settings.window.update(cx, |_, window, _| platform::ask(window, &dialog))
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let Some(reply) = reply.await.ok().flatten() else { return };
            if !dialog.affirms(&reply) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let deleted = match this.library.as_mut() {
                    Some(library) => library.delete(&id, &DeviceKeychain),
                    None => Err(crate::host_library::UNAVAILABLE.into()),
                };
                if let Err(error) = deleted {
                    this.settings_notice(&format!("Could Not Delete {name}"), &error, cx);
                }
                this.refresh_hosts(cx);
                if let Some(draft) = this.draft_mut() {
                    draft.dirty = false;
                }
                this.settings_pop(cx);
                this.show_settings(cx);
            });
        })
        .detach();
    }

    pub(super) fn confirm_forget_pin(&mut self, endpoint: &str, cx: &mut Context<Self>) {
        let Some(path) = known_hosts::pins_path() else { return };
        let Some(settings) = &self.settings else { return };
        let Ok(text) = known_hosts::load_pins(&path) else {
            self.show_settings(cx);
            return;
        };
        let Some(pin) = known_hosts::pins(&text).into_iter().find(|pin| pin.endpoint == endpoint)
        else {
            self.show_settings(cx);
            return;
        };
        let dialog = Dialog::confirm(
            format!("Forget the Host Key for {}?", pin.endpoint),
            Some(pin.fingerprint.clone()),
            "Forget Key",
            Role::Destructive,
            Vec::new(),
        );
        let window = settings.window;
        let Ok(reply) = window.update(cx, |_, window, _| platform::ask(window, &dialog)) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            if !reply.await.ok().flatten().as_ref().is_some_and(|reply| dialog.affirms(reply)) {
                return;
            }
            let result = known_hosts::forget(&path, &pin);
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    let _ = window.update(cx, |_, window, _| {
                        this.notice("Could Not Forget Host Key", &error.to_string(), window);
                    });
                }
                this.show_settings(cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled() -> Draft {
        let mut draft = Draft::blank();
        draft.edit.hostname = "h.example".into();
        draft.edit.username = "ada".into();
        draft
    }

    #[test]
    fn save_leaves_a_password_nobody_touched() {
        let edit = HostEdit { id: Some("A".into()), ..Draft::blank().edit };
        // Opened with nothing read from the keychain, and saved as it is.
        let untouched = Draft::of(edit.clone(), String::new());
        assert_eq!(untouched.password_to_save(), None);
        // Cleared on purpose: forgotten.
        let mut cleared = Draft::of(edit.clone(), "saved".into());
        cleared.password.clear();
        cleared.secret_touched = true;
        assert_eq!(cleared.password_to_save(), Some(String::new()));
        // Choosing Key lets go of the password; choosing it again changes nothing.
        let mut keyed = Draft::of(edit.clone(), "saved".into());
        keyed.choose_key(true);
        assert_eq!(keyed.password_to_save(), Some(String::new()));
        let mut same = Draft::of(edit, "saved".into());
        same.choose_key(false);
        assert_eq!(same.password_to_save(), None);
    }

    #[test]
    fn a_port_that_is_not_one_keeps_save_off() {
        assert_eq!(port_of(""), Some(22));
        assert_eq!(port_of(" 2222 "), Some(2222));
        assert_eq!(port_of("65535"), Some(65535));
        for bad in ["65536", "99999", "0", "22x", "-1"] {
            assert_eq!(port_of(bad), None, "{bad}");
        }
        let mut draft = filled();
        assert!(draft.can_save());
        draft.port = "70000".into();
        assert!(!draft.can_save());
    }
}
