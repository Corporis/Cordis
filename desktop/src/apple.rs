//! Settings and workspace integration for the macOS service backend.

mod rows;

use gpui::{Context, Window};
use serde_json::{Value, json};
use tether_desktop::dialog::{Action, Dialog, Role};
use tether_desktop::keys::{KeyBindings, binding_slots};
use tether_desktop::settings::Route;
use tether_desktop::tab_menu::Entry;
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
}

impl Desktop {
    pub(crate) fn local_machine(&self) -> Option<&str> {
        self.apple.state["localMachine"].as_str().filter(|name| !name.is_empty())
    }

    /// `true` for a quick-terminal chord macOS would not register.
    pub(crate) fn apply_global_shortcuts(&self) -> [bool; 2] {
        platform::quick_shortcuts(self.bindings.global())
    }

    pub(crate) fn poll_apple(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(response) = platform::apple_service(&json!({"action":"state"})) else {
            return false;
        };
        let Ok(state) = response else { return true };
        if self.apple.state == state {
            return true;
        }
        let old = std::mem::replace(&mut self.apple.state, state);
        let imported = self.take_credential(&old);
        if old["revision"] != self.apple.state["revision"]
            || old["scope"] != self.apple.state["scope"]
        {
            self.reopen_library(cx);
        }
        if old["shortcuts"] != self.apple.state["shortcuts"]
            || old["scope"] != self.apple.state["scope"]
        {
            self.adopt_apple_bindings();
        }
        self.receive_handoff(&old, cx);
        if imported {
            self.open_settings(Some(Route::showing(None)), cx);
        } else {
            self.refresh_apple_settings(cx);
        }
        true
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

    /// A library that cannot be opened again keeps the one already open;
    /// `open` has said why.
    fn reopen_library(&mut self, cx: &mut Context<Self>) {
        if let Ok(library) = crate::host_library::open() {
            self.library = Some(library);
            self.hosts = self.listed();
            self.sync(cx);
        }
    }

    fn adopt_apple_bindings(&mut self) {
        let keys = self.apple.state["shortcuts"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(id, value)| Some((id.clone(), binding_slots(value)?)))
            .collect();
        self.bindings = crate::commands::Bindings::new(keys);
        self.quick_unregistered = self.apply_global_shortcuts();
    }

    /// `WorkspaceView`: a workspace handed over opens at once while this
    /// window is in front; one saved from before opens at launch, or once
    /// the library holds its hosts. Otherwise it waits in Settings.
    fn receive_handoff(&mut self, old: &Value, cx: &mut Context<Self>) {
        let state = &self.apple.state;
        let launched = old.is_null() || old["revision"] != state["revision"];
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

    pub(crate) fn sync_apple_bindings(
        &self,
        old: &KeyBindings,
        next: &KeyBindings,
    ) -> Result<bool, String> {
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
        if let Some(reply) = platform::apple_service(&json!({
            "action":"shortcuts","ids":ids,"bindings":wire,
            "scope":self.library.as_ref().map_or("local", |library| library.scope())
        })) {
            reply?;
            return Ok(true);
        }
        Ok(false)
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
