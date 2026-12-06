//! A host key, checked against the pins and `known_hosts`: a new one is
//! asked about, a changed one compared with the one it replaces, a revoked
//! one refused.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cordis_core::ssh::{Endpoint, HostKey, HostVerifier};
use cordis_desktop_core::dialog::Dialog;
use cordis_desktop_core::known_hosts::{self, Verdict};
use cordis_desktop_core::login;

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
    async fn verify(&self, host: &Endpoint, key: &HostKey) -> cordis_core::ssh::Verdict {
        if self.trusts(host, key).await {
            cordis_core::ssh::Verdict::Trusted
        } else {
            cordis_core::ssh::Verdict::Rejected
        }
    }

    /// A banner that sends the person to sign in first (Tailscale SSH's
    /// check mode): Sign In opens its link, and the login, which the server
    /// holds until then, goes on by itself.
    fn authorities(&self, host: &Endpoint) -> Vec<String> {
        let system =
            known_hosts::system_path().as_deref().map(known_hosts::read).unwrap_or_default();
        known_hosts::authorities(&system, &host.host, host.port)
    }

    fn told(&self, _host: &Endpoint, banner: &str) {
        let Some(link) = login::sign_in_link(banner) else { return };
        let asker = self.asker.clone();
        let place = self.destination.0.clone();
        self.asker.runtime.spawn(async move {
            if asker.ask(login::sign_in(&place)).await.is_some() {
                crate::platform::push_command(crate::platform::Command::OpenUrl(link));
            }
        });
    }
}

impl Trust {
    async fn trusts(&self, host: &Endpoint, key: &HostKey) -> bool {
        if let Some(problem) = &key.certificate_problem {
            return self.refuse(format!("{} {problem}", host.host));
        }
        // A certificate from an authority `known_hosts` trusts for this
        // name stands for the key; otherwise the key itself must be known.
        let trusted = if key.authority.is_some() {
            self.not_revoked(host, key)
        } else {
            self.known(host, key).await
        };
        if !trusted {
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

    /// A key a trusted authority vouched for is still refused when
    /// `known_hosts` revokes it.
    fn not_revoked(&self, host: &Endpoint, key: &HostKey) -> bool {
        let system =
            known_hosts::system_path().as_deref().map(known_hosts::read).unwrap_or_default();
        let verdict = known_hosts::verdict(
            "",
            &system,
            &host.host,
            host.port,
            &key.algorithm,
            &key.fingerprint,
        );
        match verdict {
            Verdict::Changed(reason) => self.refuse(reason),
            _ => true,
        }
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
            Verdict::KeyChanged { was } => self.replace(host, key, &was, pins_path).await,
            Verdict::Unknown => self.trust_new(host, key, &system, pins_path).await,
        }
    }

    /// A key other than the one on record: the two compared, and this one
    /// pinned in its place only if the person says so.
    async fn replace(
        &self,
        host: &Endpoint,
        key: &HostKey,
        was: &str,
        pins_path: Option<PathBuf>,
    ) -> bool {
        let question =
            login::key_changed(&host.host, host.port, &key.algorithm, was, &key.fingerprint);
        if self.asker.ask(question).await.is_none() {
            self.declined.store(true, Ordering::Relaxed);
            return false;
        }
        let Some(path) = pins_path else { return true };
        match known_hosts::replace(&path, &host.host, host.port, &key.algorithm, &key.fingerprint) {
            Ok(()) => true,
            Err(error) => self.refuse(format!("Could not save the host key: {error}")),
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
        let Some(reply) = self.asker.ask(question).await else {
            self.declined.store(true, Ordering::Relaxed);
            return false;
        };
        if login::published_differs(&reply, &key.fingerprint) {
            return self.refuse(login::NOT_PUBLISHED.into());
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
            cordis_desktop_core::dialog::Role::Confirm,
            Vec::new(),
        );
        if self.asker.ask(question).await.is_none() {
            self.declined.store(true, Ordering::Relaxed);
            return false;
        }
        true
    }
}
