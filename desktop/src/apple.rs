//! Settings and workspace integration for the macOS service backend.

mod library;
mod rows;

use gpui::{Context, Window};
use serde_json::{Value, json};
use tether_desktop_core::dialog::{Action, Dialog, Role};
use tether_desktop_core::keys::KeyBindings;
use tether_desktop_core::settings::Route;
use tether_desktop_core::tab_menu::Entry;
use tether_ui::SettingsEvent;

use crate::{platform, workspace::Desktop};

#[derive(Default)]
pub(crate) struct Apple {
    state: Value,
    credential: Value,
    /// What Trusted Devices has been given: a name for this device, another
    /// device's pairing code, and the card that code was read as.
    device_name: String,
    pairing_code: String,
    candidate: Option<Value>,
    /// Bumped to start Identities' fields over from what the page says.
    pub(crate) serial: u64,
    /// The workspace about to open was saved, not just handed over: a
    /// library without its hosts yet leaves it for later, unsaid.
    resume_quietly: bool,
    /// Which write of the library the services were last handed.
    pushed: Option<u64>,
    /// The failure last said, so a poll that keeps failing says it once.
    reported: Option<String>,
}

impl Desktop {
    /// The host list's Sync: the library through iCloud, both ways, where
    /// the Apple services run; elsewhere the library listed again. Said in
    /// a dialog when it could not.
    pub(crate) fn sync_library(&mut self, cx: &mut Context<Self>) {
        match platform::apple_service(&json!({"action":"sync"})) {
            Some(Err(error)) => self.tell(Dialog::notice("Could Not Sync", error), cx),
            Some(Ok(_)) => {
                self.poll_apple(cx);
            }
            None => self.refresh_hosts(cx),
        }
    }

    /// The library is being brought up to date through iCloud.
    pub(crate) fn syncing(&self) -> bool {
        self.apple.state["syncing"] == true
    }

    pub(crate) fn local_machine(&self) -> Option<&str> {
        self.apple.state["localMachine"].as_str().filter(|name| !name.is_empty())
    }

    /// What this Mac is called, as its owner named it: Handoff's question
    /// names it.
    pub(crate) fn computer_name(&self) -> Option<String> {
        let name = self.apple.state["computerName"].as_str()?.trim();
        (!name.is_empty()).then(|| name.to_owned())
    }

    /// `true` for a quick-terminal chord macOS would not register.
    pub(crate) fn apply_global_shortcuts(&self) -> [bool; 2] {
        platform::quick_shortcuts(self.bindings.global())
    }

    /// What the services hold for this window, every 750 ms: the library
    /// changes and shortcuts they were handed, and their state. `false`
    /// when there are no services to ask.
    pub(crate) fn poll_apple(&mut self, cx: &mut Context<Self>) -> bool {
        let state = match platform::apple_service(&json!({"action":"state"})) {
            None => return false,
            Some(Err(error)) => {
                self.fail("Could Not Reach Apple Services", &error, cx);
                return true;
            }
            Some(Ok(state)) => state,
        };
        // An export the toolkit caught for them (an iPhone's).
        for token in platform::credential_tokens() {
            let request = json!({"action":"credentialToken","token":token});
            if let Some(Err(error)) = platform::apple_service(&request) {
                self.fail("Could Not Import", &error, cx);
            }
        }
        let wanted = state["wantsLibrary"] == true;
        let applied = (wanted || state["libraryChanges"].as_u64().unwrap_or(0) > 0)
            && self.exchange_library(wanted, cx);
        if applied {
            self.hosts = self.listed();
            self.sync(cx);
        }
        if state["keyBindingChanges"].as_u64().unwrap_or(0) > 0 {
            self.take_key_bindings(cx);
        }
        if self.apple.state == state && !applied {
            return true;
        }
        let old = std::mem::replace(&mut self.apple.state, state);
        // This Mac's name, the first time the services give it: Handoff offers it.
        if old["localMachine"] != self.apple.state["localMachine"] {
            self.follow_handoff(cx);
        }
        self.tell_credential_problem(&old, cx);
        let imported = self.take_credential(&old);
        self.receive_handoff(&old, applied, cx);
        if imported {
            self.open_settings(Some(Route::showing(None)), cx);
        } else {
            self.refresh_apple_settings(cx);
        }
        true
    }

    /// An export that could not be read is said once, as it arrives: the
    /// export was started in the password manager, so nothing here waits on it.
    fn tell_credential_problem(&self, old: &Value, cx: &mut Context<Self>) {
        let problem = &self.apple.state["credentialProblem"];
        if let Some(text) = problem.as_str()
            && *problem != old["credentialProblem"]
        {
            let dialog =
                tether_desktop_core::dialog::Dialog::notice("Could Not Import Credentials", text);
            self.tell(dialog, cx);
        }
    }

    /// A password manager's export, newly arrived: `true` when there is one to show.
    fn take_credential(&mut self, old: &Value) -> bool {
        let state = &self.apple.state;
        if old["credential"]["id"] == state["credential"]["id"] {
            return false;
        }
        self.apple.credential = state["credential"].clone();
        !self.apple.credential.is_null()
    }

    /// `WorkspaceView`: a workspace handed over opens at once while this
    /// window is in front; one saved from before opens at launch, or once
    /// iCloud brought the library its hosts. Otherwise it waits in Settings.
    fn receive_handoff(&mut self, old: &Value, applied: bool, cx: &mut Context<Self>) {
        let state = &self.apple.state;
        let launched = old.is_null() || applied;
        let saved = launched && state["handoffSaved"] == true;
        let arrived = !old.is_null()
            && old["handoffToken"] != state["handoffToken"]
            && state["handoffReceived"] == true;
        let in_front = cx.active_window().and_then(|window| window.downcast::<Desktop>()).is_some();
        if saved || (arrived && in_front) {
            self.apple.resume_quietly = saved && !arrived;
            platform::push_command(platform::Command::AcceptHandoff);
        }
    }

    pub(crate) fn apple_event(&mut self, event: &SettingsEvent, cx: &mut Context<Self>) -> bool {
        match event {
            SettingsEvent::Button(id) if id.starts_with("apple/") => {
                self.apple_button(&id["apple/".len()..], cx);
                true
            }
            SettingsEvent::Changed(id, text) if id.starts_with("apple/") => {
                match &id["apple/".len()..] {
                    "device-name" => self.apple.device_name = text.clone(),
                    "pair-code" => {
                        self.apple.pairing_code = text.clone();
                        self.apple.candidate = None;
                    }
                    _ => {}
                }
                true
            }
            SettingsEvent::Picker(id) if id.starts_with("apple/host/") => {
                if let Ok(index) = id["apple/host/".len()..].parse() {
                    self.pick_credential_host(index, cx);
                }
                true
            }
            SettingsEvent::Toggled(id, on) if id.starts_with("apple/") => {
                self.toggle_credential_secret(&id["apple/".len()..], *on, cx);
                true
            }
            _ => false,
        }
    }

    fn apple_button(&mut self, action: &str, cx: &mut Context<Self>) {
        match action {
            "sync" => self.apple_action(json!({"action":"sync"}), cx),
            "devices" => self.apple_action(json!({"action":"devices"}), cx),
            "setup" => self.apple_action(json!({"action":"setUpDevices"}), cx),
            "enable" => {
                let name = self.apple.device_name.clone();
                self.apple_action(json!({"action":"enableDevice","name":name}), cx);
            }
            "copy-code" => {
                let code = string(&self.apple.state["pairingCode"]).to_owned();
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(code));
            }
            "review" => self.review_device(cx),
            "trust" => self.trust_device(cx),
            "send" => self.send_handoff(cx),
            "receive" => platform::push_command(platform::Command::AcceptHandoff),
            "cancel" => {
                let request = json!({"action":"credentialCancel","id":self.apple.credential["id"]});
                self.apple_action(request, cx);
            }
            "import" => self.import_credentials(cx),
            _ => self.device_button(action, cx),
        }
    }

    /// Pair, revoke, approve and reject: each names its device or request.
    fn device_button(&mut self, action: &str, cx: &mut Context<Self>) {
        let Some((verb, id)) = action.split_once('/') else { return };
        match verb {
            "pair" | "revoke" => self.change_peer(verb, id, cx),
            "approve" | "reject" => {
                let request = json!({"action":"respond","id":id,"approve":verb == "approve"});
                self.apple_action(request, cx);
            }
            _ => {}
        }
    }

    fn apple_action(&mut self, request: Value, cx: &mut Context<Self>) {
        if let Some(Err(error)) = platform::apple_service(&request) {
            self.settings_notice("Apple Services", &error, cx);
        }
        self.poll_apple(cx);
    }

    /// Review Device: the code read as a card, its fingerprint shown before
    /// anything is trusted.
    fn review_device(&mut self, cx: &mut Context<Self>) {
        let code = self.apple.pairing_code.trim().to_owned();
        if code.is_empty() {
            return;
        }
        match platform::apple_service(&json!({"action":"reviewDevice","code":code})) {
            Some(Ok(card)) => self.apple.candidate = Some(card),
            Some(Err(error)) => self.settings_notice("Could Not Read Pairing Code", &error, cx),
            None => {}
        }
        self.show_settings(cx);
    }

    /// Trust This Device: the card reviewed, and only with the fingerprint shown.
    fn trust_device(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.apple.candidate.take() else { return };
        let request = json!({
            "action":"trustDevice", "code": self.apple.pairing_code.trim(),
            "fingerprint": card["fingerprint"],
        });
        self.apple.pairing_code.clear();
        self.apple.serial += 1;
        self.apple_action(request, cx);
        self.show_settings(cx);
    }

    fn import_credentials(&mut self, cx: &mut Context<Self>) {
        let chosen: Vec<_> = array(&self.apple.credential["items"])
            .iter()
            .filter(|item| {
                item["host"].is_string()
                    && ["password", "code", "key"].iter().any(|key| item[*key] == true)
            })
            .cloned()
            .collect();
        if !chosen.is_empty() {
            let id = self.apple.credential["id"].clone();
            self.apple_action(json!({"action":"credentialImport","id":id,"items":chosen}), cx);
        }
    }

    fn toggle_credential_secret(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        if let Some((field @ ("password" | "code" | "key"), index)) = id.split_once('/')
            && let Ok(index) = index.parse::<usize>()
            && let Some(item) =
                self.apple.credential["items"].as_array_mut().and_then(|items| items.get_mut(index))
        {
            item[field] = Value::Bool(on);
            self.show_settings(cx);
        }
    }

    fn change_peer(&mut self, verb: &str, id: &str, cx: &mut Context<Self>) {
        let group = if verb == "pair" { "discovered" } else { "trusted" };
        let Some(device) = array(&self.apple.state[group]).iter().find(|device| device["id"] == id)
        else {
            return;
        };
        let name = string(&device["name"]);
        let label = if verb == "pair" { "Pair" } else { "Revoke" };
        let mut dialog =
            Dialog::confirm(format!("{label} {name}?"), None, label, Role::Confirm, Vec::new());
        if let Some(fingerprint) = device["fingerprint"].as_str() {
            dialog.detail = Some(fingerprint.into());
        }
        let request = json!({"action":verb,"id":id,"fingerprint":device["fingerprint"]});
        let Some(reply) = self.ask_settings(&dialog, cx) else { return };
        cx.spawn(async move |this, cx| {
            if reply.await.ok().flatten().is_some_and(|reply| dialog.affirms(&reply)) {
                let _ = this.update(cx, |this, cx| this.apple_action(request, cx));
            }
        })
        .detach();
    }

    fn pick_credential_host(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(item) = array(&self.apple.credential["items"]).get(index) else { return };
        let identity = item["id"].clone();
        let generation = self.apple.credential["id"].clone();
        let hosts: Vec<_> = self
            .hosts
            .iter()
            .filter(|host| !host.is_local())
            .map(|host| (host.id.clone(), host.display_name()))
            .collect();
        let entries = menu_items(hosts.iter().map(|(_, name)| name.as_str()));
        cx.spawn(async move |this, cx| {
            let Some((host, _)) = platform::menu(&entries).and_then(|index| hosts.get(index))
            else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.apple.credential["id"] != generation {
                    return;
                }
                if let Some(item) = this.apple.credential["items"]
                    .as_array_mut()
                    .and_then(|items| items.get_mut(index))
                    && item["id"] == identity
                {
                    item["host"] = json!(host);
                    for field in ["password", "code", "key"] {
                        item[field] = Value::Bool(false);
                    }
                }
                this.show_settings(cx);
            });
        })
        .detach();
    }

    /// Take Over, run on the device being left (`offerTakeOver`): one
    /// nearby device is handed this workspace at once; several are named,
    /// and Cancel keeps it here. Receiving stays automatic.
    pub(crate) fn send_handoff(&mut self, cx: &mut Context<Self>) {
        let peers = array(&self.apple.state["nearby"]).to_vec();
        let snapshot = self.handoff_snapshot();
        if peers.is_empty() || array(&snapshot["pages"]).is_empty() {
            return;
        }
        if let [peer] = peers.as_slice() {
            self.hand_off(&peer["id"], snapshot, cx);
            return;
        }
        let dialog = Dialog::new("Take Over", None, Vec::new(), take_over_actions(&peers));
        let asker = self.asker(None);
        cx.spawn(async move |this, cx| {
            let Some(reply) = asker.ask(dialog).await else { return };
            // The actions are Cancel, then one per device in order.
            let Some(peer) = reply.action.checked_sub(1).and_then(|index| peers.get(index)) else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.hand_off(&peer["id"], snapshot, cx));
        })
        .detach();
    }

    fn hand_off(&mut self, peer: &Value, snapshot: Value, cx: &mut Context<Self>) {
        self.apple_action(json!({"action":"handoffSend","peer":peer,"snapshot":snapshot}), cx);
    }

    /// Opens the workspace this device was handed — or, at launch, the one
    /// it was handed before — and lets go of it once it has opened. What
    /// Open Received Workspace and an arrival in front call.
    pub(crate) fn accept_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let quiet = std::mem::take(&mut self.apple.resume_quietly);
        if let Some(Ok(snapshot)) = platform::apple_service(&json!({"action":"handoffPeek"}))
            && !snapshot.is_null()
            && self.open_handoff(&snapshot, quiet, window, cx)
        {
            let _ = platform::apple_service(&json!({"action":"handoffConsume"}));
        }
        self.poll_apple(cx);
    }

    /// Tells iCloud which shortcuts changed, as `window.json` now has them.
    pub(crate) fn sync_apple_bindings(
        &self,
        old: &KeyBindings,
        next: &KeyBindings,
    ) -> Result<(), String> {
        let ids: std::collections::BTreeSet<_> = old
            .keys()
            .chain(next.keys())
            .filter(|id| old.get(*id) != next.get(*id))
            .cloned()
            .collect();
        let mut wire = serde_json::to_value(next).map_err(|error| error.to_string())?;
        if let Some(values) = wire.as_object_mut() {
            for slots in values.values_mut().filter_map(Value::as_array_mut) {
                for slot in slots.iter_mut().filter(|slot| slot.is_object()) {
                    match slot["key"].as_str() {
                        Some("enter") => slot["key"] = json!("return"),
                        Some("plus") => slot["key"] = json!("+"),
                        _ => {}
                    }
                }
            }
        }
        let request = json!({
            "action":"shortcuts","ids":ids,"bindings":wire,
            "scope":self.library.as_ref().map_or("local", |library| library.scope())
        });
        platform::apple_service(&request).unwrap_or(Ok(Value::Null)).map(drop)
    }
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// Take Over's question: Cancel, then each nearby device by name.
fn take_over_actions(peers: &[Value]) -> Vec<Action> {
    let named = peers.iter().map(|peer| Action::confirm(string(&peer["name"])));
    std::iter::once(Action::cancel("Cancel")).chain(named).collect()
}

fn menu_items<'a>(titles: impl Iterator<Item = &'a str>) -> Vec<Entry> {
    titles
        .enumerate()
        .map(|(choice, title)| Entry::Item {
            title: title.to_owned(),
            enabled: true,
            checked: false,
            choice,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_over_names_each_device_after_cancel() {
        let peers = [json!({"id":"A","name":"iPad"}), json!({"id":"B","name":"Mac mini"})];
        let actions = take_over_actions(&peers);
        let titles: Vec<&str> = actions.iter().map(|action| action.title.as_str()).collect();
        assert_eq!(titles, ["Cancel", "iPad", "Mac mini"]);
        assert_eq!(actions[0].role, Role::Cancel);
        assert!(actions[1..].iter().all(|action| action.role != Role::Cancel));
    }
}
