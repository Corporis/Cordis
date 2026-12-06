//! The hosts the Files app's extension may log in to (Decisions/0037),
//! handed over whenever they change: a snapshot in the app's keychain
//! group, beside the secrets it names, and the hosts the Files app lists.

use cordis_desktop_core::hosts::Host;
use cordis_desktop_core::known_hosts;
use cordis_desktop_core::shared_hosts::{ACCOUNT, KeyFile, SERVICE, Snapshot};
use serde_json::json;

use crate::platform::{self, secrets};
use crate::workspace::Desktop;

/// How often the hosts are looked at again.
const SHARE_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

impl Desktop {
    /// Writes the snapshot when it differs from the last one written, and
    /// tells the Files app which hosts to list when those changed. Asked
    /// every few seconds: a host key trusted at a login changes it too.
    pub(crate) fn share_hosts(&mut self) {
        // Key files and known hosts are read to compare: not every poll.
        let now = std::time::Instant::now();
        if self.apple.shared_at.is_some_and(|at| now.duration_since(at) < SHARE_EVERY) {
            return;
        }
        self.apple.shared_at = Some(now);
        let pins = known_hosts::pins_path()
            .as_deref()
            .and_then(|path| known_hosts::load_pins(path).ok())
            .unwrap_or_else(|| "[]".into());
        let system =
            known_hosts::system_path().as_deref().map(known_hosts::read).unwrap_or_default();
        let services = (secrets::PASSWORDS, secrets::CREDENTIALS);
        let snapshot = Snapshot::of(&self.hosts, &pins, &system, services, key_files);
        let Ok(text) = serde_json::to_string(&snapshot) else { return };
        if self.apple.shared.as_deref() != Some(text.as_str()) {
            // Said once a change: the next poll does not write it again.
            if let Err(error) = secrets::write(SERVICE, ACCOUNT, "Cordis Hosts", &text) {
                eprintln!("cordis-desktop: hosts for Files: {error}");
            }
            self.apple.shared = Some(text);
        }
        let domains: Vec<(String, String)> =
            snapshot.hosts.iter().map(|host| (host.id.clone(), host.name.clone())).collect();
        if self.apple.domains.as_ref() == Some(&domains) {
            return;
        }
        let listed: Vec<_> =
            domains.iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
        let request = json!({"action": "fileProviderDomains", "domains": listed});
        if let Some(Err(error)) = platform::apple_service(&request) {
            eprintln!("cordis-desktop: Files: {error}");
        }
        self.apple.domains = Some(domains);
    }
}

/// `host`'s key files, as a login here would offer them.
fn key_files(host: &Host) -> Vec<KeyFile> {
    crate::connect::key_files(host)
        .into_iter()
        .filter_map(|(_, path)| {
            Some(KeyFile {
                pem: std::fs::read_to_string(&path).ok()?,
                certificate: crate::connect::current_certificate(&path),
            })
        })
        .collect()
}
