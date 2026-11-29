//! Saved passwords a host refused this run.
//!
//! A refused saved password is not offered again — not by a new tab, a
//! split, a reconnect, or a login that reaches another host through this
//! one — until the saved password changes. Only a digest is kept.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use tether_desktop_core::hosts::Host;

#[derive(Clone, Default)]
pub(crate) struct Refused(Arc<Mutex<HashMap<String, [u8; 32]>>>);

impl Refused {
    /// The host's saved password, unless that very password was refused.
    pub(crate) fn saved_password(&self, host: &Host) -> Option<String> {
        self.offered(&host.id, super::saved_password(host))
    }

    /// `saved` as it may be offered for `host`.
    fn offered(&self, host: &str, saved: Option<String>) -> Option<String> {
        let saved = saved?;
        let refused = self.0.lock().ok()?.get(host).copied();
        (refused != Some(digest(&saved))).then_some(saved)
    }

    /// `host` refused the password saved for it now.
    pub(crate) fn refuse(&self, host: &Host) {
        if let Some(saved) = super::saved_password(host) {
            self.note(&host.id, &saved);
        }
    }

    fn note(&self, host: &str, password: &str) {
        if let Ok(mut refused) = self.0.lock() {
            refused.insert(host.to_owned(), digest(password));
        }
    }

    /// `host` took `password`: whatever it refused before stands no more.
    pub(crate) fn accepted(&self, host: &Host, password: &str) {
        if let Ok(mut refused) = self.0.lock()
            && refused.get(&host.id) == Some(&digest(password))
        {
            refused.remove(&host.id);
        }
    }
}

fn digest(password: &str) -> [u8; 32] {
    Sha256::digest(password.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_saved_password_is_not_offered_until_it_changes() {
        let refused = Refused::default();
        let saved = Some("old".to_owned());
        assert_eq!(refused.offered("A", saved.clone()).as_deref(), Some("old"));
        refused.note("A", "old");
        assert_eq!(refused.offered("A", saved.clone()), None);
        // Another host's password is its own.
        assert_eq!(refused.offered("B", saved.clone()).as_deref(), Some("old"));
        // A new saved password is offered.
        assert_eq!(refused.offered("A", Some("new".into())).as_deref(), Some("new"));
        assert_eq!(refused.offered("A", None), None);
    }

    #[test]
    fn a_password_that_worked_lifts_its_refusal() {
        let refused = Refused::default();
        let host = Host { id: "A".into(), ..Host::local() };
        refused.note("A", "pw");
        refused.accepted(&host, "other");
        assert_eq!(refused.offered("A", Some("pw".into())), None);
        refused.accepted(&host, "pw");
        assert_eq!(refused.offered("A", Some("pw".into())).as_deref(), Some("pw"));
    }
}
