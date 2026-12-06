//! Settings ▸ Security (`SecuritySettings`): what this app was told to
//! trust and what it was told to keep — saved host keys, and the passwords
//! in this device's keychain — each visible, and each undone here.

use cordis_desktop_core::hosts::Host;
use cordis_desktop_core::known_hosts;
use cordis_desktop_core::settings::Section;
use cordis_ui::{Group, Icon, Page, Row, RowAction, Tone};

/// A Delete action's id: which keychain item.
pub(in crate::settings_window) const DELETE_PASSWORD: &str = "delete-password:";
/// A Forget action's id: which host key.
pub(in crate::settings_window) const FORGET_PIN: &str = "forget-pin:";

/// One saved password as the keychain lists it: its item and its label.
/// Never the password: listing them reads none.
pub(in crate::settings_window) type Saved = (String, String);

pub(in crate::settings_window) fn security_page(
    saved: &Result<Vec<Saved>, String>,
    hosts: &[Host],
) -> Page {
    let section = Section::Security;
    let mut keys = pin_rows();
    keys.push(Row::Note {
        text: "A host whose key changes is refused until its key here is forgotten.".into(),
        tone: Tone::Secondary,
    });
    Page {
        key: "Security".into(),
        title: section.title().into(),
        subtitle: String::new(),
        groups: vec![
            Group { header: Some("Trusted Host Keys".into()), rows: keys },
            Group { header: Some("Saved Passwords".into()), rows: password_rows(saved, hosts) },
        ],
        ..Page::default()
    }
}

/// A saved password by the host it is for — or, for one whose host is
/// gone, the label the keychain carries.
pub(in crate::settings_window) fn saved_password_name(
    item: &str,
    label: &str,
    hosts: &[Host],
) -> String {
    hosts
        .iter()
        .find(|host| host.password_id.eq_ignore_ascii_case(item))
        .map_or_else(|| label.to_owned(), Host::address)
}

fn pin_rows() -> Vec<Row> {
    let saved = known_hosts::pins_path()
        .ok_or_else(|| std::io::Error::other("No application support directory."))
        .and_then(|path| known_hosts::load_pins(&path));
    let pins = match saved {
        Ok(text) => known_hosts::pins(&text),
        Err(error) => return vec![Row::Note { text: error.to_string(), tone: Tone::Warning }],
    };
    if pins.is_empty() {
        return vec![Row::Note { text: "No host keys saved yet.".into(), tone: Tone::Secondary }];
    }
    // The fingerprint in full, monospaced: it is what an administrator
    // publishes, and checking one against the other needs every character.
    pins.into_iter()
        .map(|pin| Row::Detail {
            detail: format!("{} {}", pin.algorithm, pin.fingerprint),
            actions: vec![RowAction {
                id: format!("{FORGET_PIN}{}", pin.endpoint),
                icon: Icon::Trash,
                help: "Forget Host Key…".into(),
                enabled: true,
            }],
            title: pin.endpoint,
        })
        .collect()
}

/// Each saved password under the host it is for — or, for one whose host
/// is gone, the label the keychain carries: that one is most worth removing.
/// A list that could not be read says so, never "none".
fn password_rows(saved: &Result<Vec<Saved>, String>, hosts: &[Host]) -> Vec<Row> {
    let saved = match saved {
        Ok(saved) => saved,
        Err(error) => return vec![Row::Note { text: error.clone(), tone: Tone::Danger }],
    };
    if saved.is_empty() {
        return vec![Row::Note { text: "No passwords saved.".into(), tone: Tone::Secondary }];
    }
    saved
        .iter()
        .map(|(item, label)| Row::Actions {
            label: saved_password_name(item, label, hosts),
            value: String::new(),
            actions: vec![RowAction {
                id: format!("{DELETE_PASSWORD}{item}"),
                icon: Icon::Trash,
                help: "Delete Password…".into(),
                enabled: true,
            }],
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_password_is_named_by_its_host_or_its_label_and_can_be_deleted() {
        let host = Host {
            id: "H".into(),
            hostname: "w.example".into(),
            username: "ada".into(),
            password_id: "P1".into(),
            ..Host::local()
        };
        let saved =
            Ok(vec![("P1".into(), "Cordis — old".into()), ("P2".into(), "Cordis — gone".into())]);
        let rows = password_rows(&saved, &[host]);
        let shown: Vec<_> = rows
            .iter()
            .map(|row| match row {
                Row::Actions { label, actions, .. } => (label.clone(), actions[0].id.clone()),
                _ => panic!("a password row"),
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("ada@w.example".to_owned(), "delete-password:P1".to_owned()),
                ("Cordis — gone".to_owned(), "delete-password:P2".to_owned()),
            ]
        );
        assert!(
            matches!(&password_rows(&Ok(Vec::new()), &[])[0], Row::Note { text, .. } if text == "No passwords saved.")
        );
        let refused = password_rows(&Err("locked".into()), &[]);
        assert!(matches!(&refused[0], Row::Note { text, tone: Tone::Danger } if text == "locked"));
    }
}
