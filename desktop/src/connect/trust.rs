//! A host key, checked against the pins and `known_hosts`: a new one is
//! asked about, a changed one refused.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tether_core::ssh::{Endpoint, HostKey, HostVerifier};
use tether_desktop_core::dialog::Dialog;
use tether_desktop_core::known_hosts::{self, Verdict};
use tether_desktop_core::login;

use super::Asker;

/// `KnownHosts.verdict`, and the Trust question for a key never seen.
pub(super) struct Trust {
    pub(super) asker: Asker,
    /// Why a changed key was refused, for the failure the person is shown.
    pub(super) refusal: Mutex<Option<String>>,
    /// The person said no to a question the check asked.
    pub(super) declined: AtomicBool,
    /// The machine the login is for. A jump host's key is checked like any
    /// other, but `confirm` is a question about this one alone.
    pub(super) destination: (String, u16),
    pub(super) confirm: Option<(String, String)>,
    /// The host key, once trusted: what the MFA Device is asked about.
    pub(super) verified: Arc<Mutex<Option<String>>>,
}

#[async_trait::async_trait]
impl HostVerifier for Trust {
    async fn verify(&self, host: &Endpoint, key: &HostKey) -> tether_core::ssh::Verdict {
        if self.trusts(host, key).await {
            tether_core::ssh::Verdict::Trusted
        } else {
            tether_core::ssh::Verdict::Rejected
        }
    }
}

impl Trust {
    async fn trusts(&self, host: &Endpoint, key: &HostKey) -> bool {
        if !self.known(host, key).await {
            return false;
        }
        let is_destination =
            (host.host.as_str(), host.port) == (self.destination.0.as_str(), self.destination.1);
        if is_destination && !self.confirmed(&key.fingerprint).await {
            return false;
        }
        if let Ok(mut verified) = self.verified.lock() {
            *verified = Some(key.fingerprint.clone());
        }
        true
    }

    /// Whether the key is one this device trusts: pinned or in
    /// `known_hosts`, or new and trusted when asked.
    async fn known(&self, host: &Endpoint, key: &HostKey) -> bool {
        let pins_path = known_hosts::pins_path();
        let pins = match pins_path.as_deref().map(known_hosts::load_pins).transpose() {
            Ok(pins) => pins.unwrap_or_default(),
            Err(error) => return self.refuse(format!("Could not read saved host keys: {error}")),
        };
        let system =
            known_hosts::system_path().as_deref().map(known_hosts::read).unwrap_or_default();
        let verdict = known_hosts::verdict(
            &pins,
            &system,
            &host.host,
            host.port,
            &key.algorithm,
            &key.fingerprint,
        );
        match verdict {
            Verdict::Trusted => true,
            Verdict::Changed(reason) => self.refuse(reason),
            Verdict::Unknown => self.trust_new(host, key, &system, pins_path).await,
        }
    }

    /// A key never seen: asked about, and pinned once trusted.
    async fn trust_new(
        &self,
        host: &Endpoint,
        key: &HostKey,
        system: &str,
        pins_path: Option<PathBuf>,
    ) -> bool {
        let mut question = login::trust(&host.host, host.port, &key.algorithm, &key.fingerprint);
        // `ssh` knows this host by a key of another type: say so.
        if let Some(other) = known_hosts::other_keys(system, &host.host, host.port, &key.algorithm)
        {
            question.message = Some(match question.message.take() {
                Some(key) => format!("{key}\n{other}"),
                None => other,
            });
        }
        if self.asker.ask(question).await.is_none() {
            self.declined.store(true, Ordering::Relaxed);
            return false;
        }
        let Some(path) = pins_path else { return true };
        match known_hosts::remember(&path, &host.host, host.port, &key.algorithm, &key.fingerprint)
        {
            Ok(()) => true,
            Err(error) => self.refuse(format!("Could not save the host key: {error}")),
        }
    }

    /// Notes why the key was refused. Always `false`.
    fn refuse(&self, reason: String) -> bool {
        if let Ok(mut refusal) = self.refusal.lock() {
            *refusal = Some(reason);
        }
        false
    }

    /// Authenticate to…, when the host's profile asks first.
    async fn confirmed(&self, fingerprint: &str) -> bool {
        let Some((name, address)) = &self.confirm else { return true };
        let question = Dialog::confirm(
            format!("Authenticate to {name}?"),
            Some(format!("{address}\n{fingerprint}")),
            "Authenticate",
            tether_desktop_core::dialog::Role::Confirm,
            Vec::new(),
        );
        if self.asker.ask(question).await.is_none() {
            self.declined.store(true, Ordering::Relaxed);
            return false;
        }
        true
    }
}
