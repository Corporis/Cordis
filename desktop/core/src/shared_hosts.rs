//! What another process of this app may log in with (Decisions/0037): the
//! Files app's extension reads it and writes nothing.
//!
//! The desktop, the library's one writer, keeps a snapshot of the hosts the
//! extension can reach — their addresses, where their secrets are kept,
//! and the host keys this device already trusts — in the app's own keychain
//! group, beside the secrets themselves. The keychain's secrets stay where
//! they are; the extension is let into the same group to read them. A key
//! file, which a sandboxed extension cannot open, travels in the snapshot.
//! The extension trusts no host key it is not shown here and asks nothing:
//! what would need a question sends the person to the app.

use std::sync::atomic::{AtomicBool, Ordering};

use cordis_core::ssh::{Challenge, Endpoint, HostKey, HostVerifier, Prompter, Verdict};
use serde::{Deserialize, Serialize};

use crate::hosts::{ConnectionMethod, Host};
use crate::known_hosts;
use crate::login::{self, Prompt, Saved};
use crate::totp::Totp;

/// The keychain item the snapshot is kept in.
pub const SERVICE: &str = "Roy-Kid.Cordis.shared-hosts";
pub const ACCOUNT: &str = "hosts";

/// One keychain item, by its service and account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub service: String,
    pub account: String,
}

/// A host the extension can reach: directly, by its own address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedHost {
    pub id: String,
    pub name: String,
    pub hostname: String,
    pub port: u16,
    pub username: String,
    /// The private key kept for it in the keychain.
    pub key: Option<Item>,
    /// Its key files (`IdentityFile`, or the default ones), unencrypted
    /// ones only being of use, and each file's certificate.
    pub key_files: Vec<KeyFile>,
    /// Its saved password.
    pub password: Item,
    /// The one-time-code seed kept for it, and the prompt it answers.
    pub code: Option<Code>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyFile {
    pub pem: String,
    pub certificate: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Code {
    pub prompt: String,
    pub seed: Item,
}

/// Everything the extension knows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub hosts: Vec<SharedHost>,
    /// The host keys pinned here (`known_hosts.json`), as written.
    pub pins: String,
    /// `~/.ssh/known_hosts` as it was read, for a Mac's keys and authorities.
    pub system: String,
}

impl Snapshot {
    /// The hosts in `hosts` another process can log in to by itself: a
    /// direct route to an address, no conflict waiting, not this machine.
    /// Their secrets are named by the services they are kept under here;
    /// `key_files` reads a host's key files.
    pub fn of(
        hosts: &[Host],
        pins: &str,
        system: &str,
        (passwords, credentials): (&str, &str),
        key_files: impl Fn(&Host) -> Vec<KeyFile>,
    ) -> Self {
        let item = |service: &str, account: &str| Item {
            service: service.to_owned(),
            account: account.to_owned(),
        };
        let hosts = hosts
            .iter()
            .filter(|host| {
                !host.is_this_machine()
                    && host.problem.is_none()
                    && host.method == Some(ConnectionMethod::Direct)
                    && host.addresses().len() == 1
            })
            .map(|host| SharedHost {
                id: host.id.clone(),
                name: host.display_name(),
                hostname: host.hostname.trim().to_owned(),
                port: host.port,
                username: host.username.clone(),
                key: host.key_secret.as_deref().map(|secret| item(credentials, secret)),
                key_files: if host.key_secret.is_some() { Vec::new() } else { key_files(host) },
                password: item(passwords, &host.password_id),
                code: host.otp.as_ref().filter(|_| !host.cross_device_otp).map(|otp| Code {
                    prompt: otp.prompt.clone(),
                    seed: item(credentials, &otp.secret),
                }),
            })
            .collect();
        Self { hosts, pins: pins.to_owned(), system: system.to_owned() }
    }

    pub fn host(&self, id: &str) -> Option<&SharedHost> {
        self.hosts.iter().find(|host| host.id == id)
    }
}

/// A host key checked against what this device already trusts, and
/// nothing more: a key never seen, or one that changed, is refused, and
/// said to need the app.
pub struct Pinned {
    pins: String,
    system: String,
    /// The key was one a person would have been asked about.
    pub unknown: AtomicBool,
}

impl Pinned {
    pub fn new(snapshot: &Snapshot) -> Self {
        Self {
            pins: snapshot.pins.clone(),
            system: snapshot.system.clone(),
            unknown: AtomicBool::new(false),
        }
    }

    fn trusts(&self, host: &Endpoint, key: &HostKey) -> bool {
        if key.certificate_problem.is_some() {
            return false;
        }
        // An authority's certificate stands for the key, as in the app,
        // unless the key itself is revoked.
        let pins = if key.authority.is_some() { "" } else { &self.pins };
        let verdict = known_hosts::verdict(
            pins,
            &self.system,
            &host.host,
            host.port,
            &key.algorithm,
            &key.fingerprint,
        );
        match verdict {
            known_hosts::Verdict::Trusted => true,
            known_hosts::Verdict::Unknown if key.authority.is_some() => true,
            known_hosts::Verdict::Unknown | known_hosts::Verdict::KeyChanged { .. } => {
                self.unknown.store(true, Ordering::Relaxed);
                false
            }
            known_hosts::Verdict::Changed(_) => false,
        }
    }
}

#[async_trait::async_trait]
impl HostVerifier for Pinned {
    async fn verify(&self, host: &Endpoint, key: &HostKey) -> Verdict {
        if self.trusts(host, key) { Verdict::Trusted } else { Verdict::Rejected }
    }

    fn authorities(&self, host: &Endpoint) -> Vec<String> {
        known_hosts::authorities(&self.system, &host.host, host.port)
    }
}

/// Keyboard-interactive with nobody there: the saved password and the
/// saved code fill what they are for, and any other question ends the
/// login, as declining it would.
pub struct Unattended {
    pub password: Option<String>,
    pub code: Option<(String, Totp)>,
    /// A question was left that only a person could answer.
    pub asked: AtomicBool,
}

#[async_trait::async_trait]
impl Prompter for Unattended {
    async fn answer(&self, challenge: &Challenge) -> Option<Vec<String>> {
        let alone = challenge.prompts.len() == 1;
        let wanted = self.code.as_ref().map(|(prompt, _)| prompt.as_str());
        let answers = challenge.prompts.iter().map(|prompt| {
            let prompt = Prompt { text: prompt.text.clone(), echo: prompt.echo };
            match login::saved_for(&prompt, alone, self.password.is_some(), wanted)? {
                Saved::Password => self.password.clone(),
                Saved::Code => self.code.as_ref().map(|(_, seed)| seed.now()),
            }
        });
        let answers: Option<Vec<String>> = answers.collect();
        if answers.is_none() {
            self.asked.store(true, Ordering::Relaxed);
        }
        answers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::Otp;

    fn host(id: &str, hostname: &str) -> Host {
        Host {
            id: id.into(),
            label: id.into(),
            hostname: hostname.into(),
            username: "ada".into(),
            method: Some(ConnectionMethod::Direct),
            password_id: format!("{id}-password"),
            ..Host::local()
        }
    }

    #[test]
    fn only_a_direct_host_at_one_address_is_shared_with_its_secrets_named() {
        let mut keyed = host("lab", "lab.example");
        keyed.key_secret = Some("lab-key".into());
        keyed.otp = Some(Otp { secret: "lab-seed".into(), prompt: "Code:".into() });
        let jumped = Host { method: Some(ConnectionMethod::JumpHosts), ..host("hop", "hop") };
        let several = host("lumi", "uan01, uan02");
        let hosts = [keyed, jumped, several, Host::local()];
        let snapshot = Snapshot::of(&hosts, "[]", "", ("pw", "cred"), |_| Vec::new());
        assert_eq!(snapshot.hosts.len(), 1);
        let shared = &snapshot.hosts[0];
        assert_eq!(shared.key, Some(Item { service: "cred".into(), account: "lab-key".into() }));
        assert_eq!(shared.password.service, "pw");
        assert_eq!(shared.code.as_ref().map(|code| code.prompt.as_str()), Some("Code:"));
        let read: Snapshot =
            serde_json::from_str(&serde_json::to_string(&snapshot).unwrap()).unwrap();
        assert_eq!(read, snapshot);
    }

    #[tokio::test]
    async fn nobody_there_answers_only_what_is_saved() {
        let unattended = Unattended {
            password: Some("secret".into()),
            code: None,
            asked: AtomicBool::new(false),
        };
        let challenge = |text: &str| Challenge {
            name: String::new(),
            instruction: String::new(),
            prompts: vec![cordis_core::ssh::Prompt { text: text.into(), echo: false }],
        };
        assert_eq!(unattended.answer(&challenge("Password:")).await, Some(vec!["secret".into()]));
        assert!(!unattended.asked.load(Ordering::Relaxed));
        assert_eq!(unattended.answer(&challenge("Verification code:")).await, None);
        assert!(unattended.asked.load(Ordering::Relaxed), "a question for the person");
    }

    #[tokio::test]
    async fn a_key_never_seen_is_refused_and_said_to_need_the_app() {
        let pinned = Pinned::new(&Snapshot::default());
        let key = HostKey {
            algorithm: "ssh-ed25519".into(),
            fingerprint: "SHA256:new".into(),
            encoded: Vec::new(),
            authority: None,
            certificate_problem: None,
        };
        let endpoint = Endpoint::new("lab.example", 22);
        assert_eq!(pinned.verify(&endpoint, &key).await, Verdict::Rejected);
        assert!(pinned.unknown.load(Ordering::Relaxed));
    }
}
