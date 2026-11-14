//! What Settings ▸ Identities shows of the Apple services: iCloud
//! (`SyncSettings`), Trusted Devices (`DeviceSettings`), Handoff, and a
//! password manager's export waiting to be given hosts.

use serde_json::Value;
use tether_ui::{Group, Row, Tone};

use super::{Apple, array, string};
use crate::workspace::Desktop;

impl Desktop {
    pub(crate) fn apple_groups(&self) -> Vec<Group> {
        let apple = &self.apple;
        if apple.state.is_null() {
            return Vec::new();
        }
        let hosts = self.library.as_ref().map_or(0, |library| library.hosts().len());
        let mut groups = vec![
            Group { header: Some("iCloud".into()), rows: cloud_rows(&apple.state, hosts) },
            Group { header: Some("Trusted Devices".into()), rows: device_rows(apple) },
            Group { header: Some("Handoff".into()), rows: handoff_rows(&apple.state) },
        ];
        if !apple.credential.is_null() {
            groups.insert(0, self.credential_group());
        }
        if let Some(problem) = apple.state["credentialProblem"].as_str() {
            let rows = vec![note(problem, Tone::Warning)];
            groups.insert(0, Group { header: Some("Credential Exchange".into()), rows });
        }
        groups
    }

    fn credential_group(&self) -> Group {
        let credential = &self.apple.credential;
        let mut rows = Vec::new();
        for (index, item) in array(&credential["items"]).iter().enumerate() {
            let host = self.hosts.iter().find(|host| host.id == string(&item["host"]));
            rows.push(Row::Picker {
                id: format!("apple/host/{index}"),
                label: string(&item["title"]).into(),
                value: host.map_or_else(|| "Choose Host…".into(), |host| host.display_name()),
            });
            if host.is_some() {
                rows.extend(secret_toggles(item, index));
            }
        }
        rows.push(button("import", "Import Selected Credentials"));
        rows.push(button("cancel", "Cancel Import"));
        let header = format!("Credentials from {}", string(&credential["exporter"]));
        Group { header: Some(header), rows }
    }
}

fn secret_toggles(item: &Value, index: usize) -> Vec<Row> {
    [
        ("password", "hasPassword", "Password"),
        ("code", "hasCode", "One-Time Code"),
        ("key", "hasKey", "Private Key"),
    ]
    .into_iter()
    .filter(|(_, available, _)| item[*available] == true)
    .map(|(key, _, label)| Row::Toggle {
        id: format!("apple/{key}/{index}"),
        label: label.into(),
        symbol: None,
        on: item[key] == true,
        help: None,
    })
    .collect()
}

/// `SyncSettings`' iCloud: where the library stands, when it last synced,
/// what it holds, and whether key bindings are waiting to go up.
pub(super) fn cloud_rows(state: &Value, hosts: usize) -> Vec<Row> {
    let status = string(&state["sync"]).to_owned();
    let mut rows = vec![if state["syncing"] == true {
        Row::Value { label: "Status".into(), value: status }
    } else {
        Row::Command {
            label: "Status".into(),
            value: status,
            id: "apple/sync".into(),
            title: "Sync Now".into(),
            destructive: false,
        }
    }];
    if let Some(last) = state["lastSynced"].as_f64() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |since| since.as_secs_f64());
        rows.push(Row::Value { label: "Last Synced".into(), value: ago(now - last) });
    }
    rows.push(Row::Value { label: "Hosts".into(), value: hosts.to_string() });
    if let Some(pending) = state["keyBindingsPending"].as_u64() {
        let value = match pending {
            0 => "Included in sync".to_owned(),
            1 => "1 pending change".to_owned(),
            count => format!("{count} pending changes"),
        };
        rows.push(Row::Value { label: "Key Bindings".into(), value });
    }
    if let Some(problem) = state["syncFailure"].as_str() {
        rows.push(note(problem, Tone::Danger));
    }
    rows
}

/// `RelativeDateTimeFormatter`'s named style, as far as a sync is ever ago.
pub(super) fn ago(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    let unit =
        |count: u64, name: &str| format!("{count} {name}{} ago", if count == 1 { "" } else { "s" });
    match seconds {
        0..60 => "now".into(),
        60..3_600 => unit(seconds / 60, "minute"),
        3_600..86_400 => unit(seconds / 3_600, "hour"),
        _ => unit(seconds / 86_400, "day"),
    }
}

/// `DeviceSettings`: set up, this device's card, another device's code to
/// review, the devices paired, and their requests for a one-time code.
pub(super) fn device_rows(apple: &Apple) -> Vec<Row> {
    let state = &apple.state;
    let mut rows = if state["deviceAvailable"] == false {
        vec![button("setup", "Set Up Device Approval")]
    } else if state["deviceEnabled"] != true {
        vec![
            field("device-name", "Device Name", &apple.device_name, "My Mac"),
            button("enable", "Enable Device Approval"),
        ]
    } else {
        enabled_device_rows(apple)
    };
    if let Some(problem) = state["deviceProblem"].as_str() {
        rows.push(note(problem, Tone::Danger));
    }
    rows
}

fn enabled_device_rows(apple: &Apple) -> Vec<Row> {
    let state = &apple.state;
    let mut rows = vec![
        Row::Value { label: "This Device".into(), value: string(&state["deviceName"]).into() },
        Row::Value {
            label: "Fingerprint".into(),
            value: string(&state["deviceFingerprint"]).into(),
        },
        button("copy-code", "Copy Pairing Code"),
        field("pair-code", "Pairing Code", &apple.pairing_code, "Other device’s pairing code"),
        button("review", "Review Device"),
    ];
    if let Some(card) = &apple.candidate {
        rows.push(Row::Value { label: "Device".into(), value: string(&card["name"]).into() });
        rows.push(Row::Value {
            label: "Fingerprint".into(),
            value: string(&card["fingerprint"]).into(),
        });
        rows.push(button("trust", "Trust This Device"));
    }
    if state["localRevoked"] == true {
        rows.push(note("This device’s approval authority has been revoked.", Tone::Danger));
    }
    rows.extend(peer_rows(state));
    rows.push(button("devices", "Check Approval Requests"));
    rows.extend(array(&state["requests"]).iter().flat_map(request_rows));
    rows
}

/// Devices found and not yet paired, then those paired.
fn peer_rows(state: &Value) -> Vec<Row> {
    let trusted = array(&state["trusted"]);
    let discovered = array(&state["discovered"])
        .iter()
        .filter(|device| !trusted.iter().any(|peer| peer["id"] == device["id"]))
        .map(|device| {
            let name = string(&device["name"]);
            button(&format!("pair/{}", string(&device["id"])), &format!("Pair with {name}…"))
        });
    let paired = trusted.iter().map(|device| Row::Button {
        id: format!("apple/revoke/{}", string(&device["id"])),
        title: format!("Revoke {}…", string(&device["name"])),
        destructive: true,
    });
    discovered.chain(paired).collect()
}

/// Another device asking this one for a code: who, for which account, the
/// host key it saw, and Approve or Reject.
fn request_rows(request: &Value) -> Vec<Row> {
    let id = string(&request["id"]);
    vec![
        Row::Value {
            label: string(&request["device"]).into(),
            value: string(&request["account"]).into(),
        },
        Row::Value { label: "Host Key".into(), value: string(&request["fingerprint"]).into() },
        button(&format!("approve/{id}"), "Approve"),
        Row::Button { id: format!("apple/reject/{id}"), title: "Reject".into(), destructive: true },
    ]
}

pub(super) fn handoff_rows(state: &Value) -> Vec<Row> {
    let mut rows = Vec::new();
    if !array(&state["nearby"]).is_empty() {
        rows.push(button("send", "Send Workspace…"));
    }
    if state["handoffReceived"] == true {
        rows.push(button("receive", "Open Received Workspace"));
    }
    if rows.is_empty() {
        rows.push(Row::Value { label: "Nearby Trusted Devices".into(), value: "None".into() });
    }
    rows
}

fn button(id: &str, title: &str) -> Row {
    Row::Button { id: format!("apple/{id}"), title: title.into(), destructive: false }
}

fn field(id: &str, label: &str, value: &str, placeholder: &str) -> Row {
    Row::Field {
        id: format!("apple/{id}"),
        label: label.into(),
        value: value.into(),
        placeholder: placeholder.into(),
        secure: false,
    }
}

fn note(text: &str, tone: Tone) -> Row {
    Row::Note { text: text.into(), tone }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn ids(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .filter_map(|row| match row {
                Row::Button { id, .. } | Row::Field { id, .. } | Row::Command { id, .. } => {
                    Some(id.clone())
                }
                Row::Value { label, .. } => Some(label.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn icloud_says_when_it_synced_what_it_holds_and_what_waits() {
        let rows =
            cloud_rows(&json!({"sync":"Up to date","lastSynced":0.0,"keyBindingsPending":2}), 3);
        assert_eq!(ids(&rows), ["apple/sync", "Last Synced", "Hosts", "Key Bindings"]);
        assert!(matches!(&rows[0], Row::Command { label, .. } if label == "Status"));
        let value = |label: &str| {
            rows.iter().find_map(|row| match row {
                Row::Value { label: shown, value } if shown == label => Some(value.clone()),
                _ => None,
            })
        };
        assert_eq!(value("Hosts").as_deref(), Some("3"));
        assert_eq!(value("Key Bindings").as_deref(), Some("2 pending changes"));
        let quiet = cloud_rows(&json!({"sync":"Syncing","syncing":true,"keyBindingsPending":0}), 0);
        assert_eq!(ids(&quiet), ["Status", "Hosts", "Key Bindings"]);
        assert!(matches!(&quiet[2], Row::Value { value, .. } if value == "Included in sync"));
    }

    #[test]
    fn a_sync_is_said_as_how_long_ago() {
        assert_eq!(ago(-3.0), "now");
        assert_eq!(ago(59.0), "now");
        assert_eq!(ago(60.0), "1 minute ago");
        assert_eq!(ago(7_200.0), "2 hours ago");
        assert_eq!(ago(200_000.0), "2 days ago");
    }

    #[test]
    fn trusted_devices_go_from_set_up_to_reviewing_and_answering() {
        let mut apple = Apple { state: json!({"deviceAvailable": false}), ..Apple::default() };
        assert_eq!(ids(&device_rows(&apple)), ["apple/setup"]);
        apple.state = json!({"deviceAvailable": true, "deviceEnabled": false});
        assert_eq!(ids(&device_rows(&apple)), ["apple/device-name", "apple/enable"]);
        apple.state = json!({
            "deviceAvailable": true, "deviceEnabled": true, "deviceName": "Mac",
            "deviceFingerprint": "AB", "pairingCode": "code",
            "discovered": [{"id": "D1", "name": "Pad"}, {"id": "P1", "name": "Phone"}],
            "trusted": [{"id": "P1", "name": "Phone"}],
            "requests": [{"id": "R1", "device": "Phone", "account": "ada@h:22", "fingerprint": "SHA256:x"}],
        });
        apple.candidate = Some(json!({"name": "Laptop", "fingerprint": "CD"}));
        assert_eq!(
            ids(&device_rows(&apple)),
            [
                "This Device",
                "Fingerprint",
                "apple/copy-code",
                "apple/pair-code",
                "apple/review",
                "Device",
                "Fingerprint",
                "apple/trust",
                "apple/pair/D1",
                "apple/revoke/P1",
                "apple/devices",
                "Phone",
                "Host Key",
                "apple/approve/R1",
                "apple/reject/R1",
            ]
        );
    }

    #[test]
    fn a_received_workspace_waits_in_settings_only_until_it_is_opened() {
        assert_eq!(ids(&handoff_rows(&json!({}))), ["Nearby Trusted Devices"]);
        let waiting = json!({"handoffReceived": true, "nearby": [{"id": "P", "name": "Phone"}]});
        assert_eq!(ids(&handoff_rows(&waiting)), ["apple/send", "apple/receive"]);
    }
}
