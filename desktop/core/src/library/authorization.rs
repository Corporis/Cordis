//! Remote Authorization (`AuthorizationProvider`): a public key put in a
//! host's `authorized_keys` over a connection already logged in, or a
//! request prepared for its administrator; and taking it out again.
//!
//! The records live in the library (`IdentitySnapshot.authorizations`) so
//! a revoke can find what an install left, even when the network dropped
//! between the two. Nothing the person typed is run as shell text.

use serde_json::{Value, json};

use super::snapshot::{pairs, set_pair};
use super::{INVALID, Keychain, Library, new_id};

/// The kinds of key a server is asked to authorize.
const ALGORITHMS: [&str; 3] = ["ssh-ed25519", "ecdsa-sha2-nistp256", "ssh-rsa"];
const MAX_BLOB: usize = 16_384;

/// `authorized_keys`, written over a connection here.
pub const INSTALLED_HERE: &str = "authorized_keys";
/// For an administrator to install.
pub const PREPARED: &str = "manual";

/// Every state a record can be in (`RemoteAuthorization.State`).
pub const STATES: [&str; 6] =
    ["awaitingAdministrator", "installed", "verified", "revocationPending", "revoked", "failed"];

/// One key a host was asked to let in (`RemoteAuthorization`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authorization {
    pub id: String,
    pub host: String,
    pub public_key: String,
    pub device: String,
    pub provider: String,
    /// One of [`STATES`].
    pub state: String,
    pub detail: Option<String>,
}

impl Authorization {
    pub fn new(host: &str, public_key: &str, device: &str, provider: &str, state: &str) -> Self {
        Self {
            id: new_id(),
            host: host.into(),
            public_key: public_key.into(),
            device: device.into(),
            provider: provider.into(),
            state: state.into(),
            detail: None,
        }
    }

    fn read(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().map(str::to_owned);
        Some(Self {
            id: text("id")?,
            host: text("hostID")?,
            public_key: text("publicKey")?,
            device: text("deviceLabel")?,
            provider: text("provider")?,
            state: text("state")?,
            detail: text("detail"),
        })
    }

    fn written(&self) -> Value {
        let mut value = json!({
            "id": self.id, "hostID": self.host, "publicKey": self.public_key,
            "deviceLabel": self.device, "provider": self.provider, "state": self.state,
        });
        if let Some(detail) = &self.detail {
            value["detail"] = json!(detail);
        }
        value
    }

    /// Whether Remove This Authorization applies: one put there from here.
    pub fn removable(&self) -> bool {
        self.provider == INSTALLED_HERE && self.state != "revoked"
    }
}

/// `AuthorizedKeysProvider.keyMaterial`: the algorithm and the key, one
/// line, the blob naming the same algorithm; the comment is dropped.
pub fn key_material(text: &str) -> Result<String, String> {
    use base64::Engine;
    let parts: Vec<&str> = text.split_whitespace().collect();
    let invalid = || INVALID.to_owned();
    if parts.len() < 2 || !ALGORITHMS.contains(&parts[0]) || text.contains(['\n', '\r']) {
        return Err(invalid());
    }
    let blob = base64::engine::general_purpose::STANDARD.decode(parts[1]).map_err(|_| invalid())?;
    if blob.len() <= 4 || blob.len() >= MAX_BLOB {
        return Err(invalid());
    }
    let length = u32::from_be_bytes(blob[..4].try_into().map_err(|_| invalid())?) as usize;
    if length == 0 || length > blob.len() - 4 || &blob[4..4 + length] != parts[0].as_bytes() {
        return Err(invalid());
    }
    Ok(format!("{} {}", parts[0], parts[1]))
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `AuthorizedKeysProvider.script`: adds or removes exactly this record's
/// line. A lock directory serialises Cordis's own writers; a temporary
/// file renamed into place, after checking nobody else changed the file
/// meanwhile, means no reader sees half a file.
pub fn script(authorization: &Authorization, remove: bool) -> Result<String, String> {
    let line = format!("{} cordis:{}", key_material(&authorization.public_key)?, authorization.id);
    Ok(edit_script(&line, !remove, None))
}

/// The comment This Mac's key carries, which the next one replaces.
const THIS_MAC_TAG: &str = "cordis:this-mac";

/// This Mac's key put in its own `authorized_keys`, in place of the one
/// before it: let in from this Mac's loopback only (`from=`), so the key
/// is no way in from anywhere else (Decisions/0039).
pub fn this_mac_script(public_key: &str) -> Result<String, String> {
    let line = format!(r#"from="127.0.0.1,::1" {} {THIS_MAC_TAG}"#, key_material(public_key)?);
    Ok(edit_script(&line, true, Some(THIS_MAC_TAG)))
}

/// `line` taken out of `authorized_keys`, with every line whose comment is
/// `replacing`, and added again when `append`.
fn edit_script(line: &str, append: bool, replacing: Option<&str>) -> String {
    let append = if append { "printf '%s\\n' \"$line\" >> \"$tmp\"" } else { ":" };
    let replacing = quoted(replacing.unwrap_or_default());
    format!(
        r#"set -eu
umask 077
d="$HOME/.ssh"
test ! -L "$d" || exit 70
mkdir -p "$d"
test -d "$d" || exit 70
mkdir "$d/.cordis-authorized-keys-lock" || exit 71
tmp=''
original=''
trap 'test -z "$tmp" || rm -f "$tmp"; test -z "$original" || rm -f "$original"; rmdir "$d/.cordis-authorized-keys-lock"' EXIT HUP INT TERM
f="$d/authorized_keys"
test ! -L "$f" || exit 70
test ! -e "$f" || test -f "$f" || exit 70
tmp=$(mktemp "$d/.cordis-keys.XXXXXXXX")
original=$(mktemp "$d/.cordis-original.XXXXXXXX")
existed=0
if test -f "$f"; then cat "$f" > "$original"; existed=1; fi
line={}
replacing={replacing}
awk -v wanted="$line" -v tag="$replacing" '$0 != wanted && (tag == "" || $NF != tag) {{ print }}' "$original" > "$tmp"
{append}
if test "$existed" = 1; then cmp -s "$f" "$original" || exit 72; else test ! -e "$f" || exit 72; fi
chmod 700 "$d"
chmod 600 "$tmp"
mv "$tmp" "$f"
tmp=''
"#,
        quoted(line)
    )
}

/// Why a script that ran did not succeed, for the person to act on.
pub fn failure(status: Option<i32>) -> String {
    let status = status.map_or_else(|| "unknown".to_owned(), |status| status.to_string());
    format!(
        "Remote authorization failed (status {status}). Check account permissions or ask its administrator."
    )
}

impl Library {
    /// `host`'s authorizations, by device name.
    pub fn authorizations(&self, host: &str) -> Vec<Authorization> {
        let mut found: Vec<Authorization> = pairs(&self.snapshot, "authorizations")
            .iter()
            .filter_map(|(_, value)| Authorization::read(value))
            .filter(|authorization| authorization.host == host)
            .collect();
        found.sort_by(|a, b| a.device.cmp(&b.device));
        found
    }

    /// The live record a new install of `key` on `host` continues, if any.
    pub fn installed(&self, host: &str, key: &str) -> Option<Authorization> {
        self.authorizations(host).into_iter().find(|authorization| {
            authorization.public_key == key
                && authorization.provider == INSTALLED_HERE
                && authorization.state != "revoked"
        })
    }

    /// Creates or replaces one record.
    pub fn keep_authorization(
        &mut self,
        authorization: &Authorization,
        keychain: &dyn Keychain,
    ) -> Result<(), String> {
        key_material(&authorization.public_key)?;
        if !STATES.contains(&authorization.state.as_str()) {
            return Err(format!(
                "“{}” is not a state an authorization can be in.",
                authorization.state
            ));
        }
        self.update(keychain, false, |state| {
            let value = Some(authorization.written());
            set_pair(state, "authorizations", &authorization.id, value);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Memory, scratch};
    use super::*;

    const KEY: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEZsYW1pbmdvRmxhbWluZ29GbGFtaW5nb0ZsYW1pbmdv";

    #[test]
    fn only_a_one_line_key_naming_its_own_algorithm_is_material() {
        assert_eq!(key_material(&format!("{KEY} ada@laptop")).unwrap(), KEY);
        for bad in [
            "",
            "ssh-ed25519",
            "ssh-dss AAAAB3NzaC1kc3MAAACBAP",
            &format!("{KEY}\nssh-ed25519 AAAA"),
            "ssh-rsa AAAAC3NzaC1lZDI1NTE5AAAAIEZsYW1pbmdvRmxhbWluZ29GbGFtaW5nb0ZsYW1pbmdv",
            "ssh-ed25519 not-base64!",
        ] {
            assert!(key_material(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_script_adds_or_removes_one_quoted_line_and_runs_nothing_typed() {
        let mut authorization = Authorization::new("H", KEY, "Laptop", INSTALLED_HERE, "failed");
        authorization.id = "A1".into();
        let add = script(&authorization, false).unwrap();
        assert!(add.contains(&format!("line='{KEY} cordis:A1'")));
        assert!(add.contains(r#"printf '%s\n' "$line" >> "$tmp""#));
        let remove = script(&authorization, true).unwrap();
        assert!(!remove.contains("printf"));
        authorization.public_key = "ssh-ed25519 $(reboot)".into();
        assert!(script(&authorization, false).is_err());
        assert!(add.contains("replacing=''"), "a device's key replaces nothing");
        assert_eq!(quoted("it's"), r"'it'\''s'");
    }

    /// This Mac's key is let in from loopback only, and the one before it
    /// goes; nothing else in the file is touched.
    #[test]
    fn this_mac_s_key_is_loopback_only_and_replaces_the_last() {
        let script = this_mac_script(&format!("{KEY} cordis-old")).unwrap();
        assert!(script.contains(&format!(r#"line='from="127.0.0.1,::1" {KEY} cordis:this-mac'"#)));
        assert!(script.contains("replacing='cordis:this-mac'"));
        assert!(script.contains(r#"printf '%s\n' "$line" >> "$tmp""#));
        assert!(this_mac_script("ssh-ed25519 $(reboot)").is_err());
    }

    /// The script itself, run on a scratch home: the old This Mac line
    /// goes, the person's own lines stay, the new one is added once.
    #[cfg(unix)]
    #[test]
    fn this_mac_s_script_runs_as_it_says() {
        let home = scratch("this-mac-keys").parent().unwrap().join("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let theirs = "ssh-ed25519 AAAAtheirs ada@laptop";
        let old = format!(r#"from="127.0.0.1,::1" {KEY} cordis:this-mac"#);
        std::fs::write(home.join(".ssh/authorized_keys"), format!("{theirs}\n{old}\n")).unwrap();
        let key = crate::library::keygen::generate("x").unwrap().public;
        let run = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(this_mac_script(&key).unwrap())
            .env("HOME", &home)
            .status()
            .unwrap();
        assert!(run.success());
        let kept = std::fs::read_to_string(home.join(".ssh/authorized_keys")).unwrap();
        let lines: Vec<&str> = kept.lines().collect();
        assert_eq!(lines.len(), 2, "{kept}");
        assert_eq!(lines[0], theirs);
        assert!(lines[1].starts_with(r#"from="127.0.0.1,::1" ecdsa-sha2-nistp256 "#));
        assert!(lines[1].ends_with(" cordis:this-mac"));
        let _ = std::fs::remove_dir_all(home.parent().unwrap());
    }

    #[test]
    fn records_are_kept_per_host_and_an_install_continues_its_own() {
        let path = scratch("authorizations");
        let keychain = Memory::default();
        let mut library = Library::open(&path).unwrap();
        let prepared = Authorization::new("H", KEY, "Phone", PREPARED, "awaitingAdministrator");
        let mut here = Authorization::new("H", KEY, "Laptop", INSTALLED_HERE, "failed");
        library.keep_authorization(&prepared, &keychain).unwrap();
        library.keep_authorization(&here, &keychain).unwrap();
        here.state = "installed".into();
        here.detail = Some("Installed.".into());
        library.keep_authorization(&here, &keychain).unwrap();
        let shown = library.authorizations("H");
        assert_eq!(
            shown.iter().map(|a| a.device.as_str()).collect::<Vec<_>>(),
            ["Laptop", "Phone"]
        );
        assert_eq!(shown[0], here);
        assert!(shown[0].removable() && !shown[1].removable());
        assert_eq!(library.installed("H", KEY).map(|a| a.id), Some(here.id.clone()));
        assert!(library.authorizations("other").is_empty());
        let bad = Authorization::new("H", "nope", "X", PREPARED, "awaitingAdministrator");
        assert!(library.keep_authorization(&bad, &keychain).is_err());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A record is kept only in a state every device reading the library
    /// knows; free text would stop one that decodes it strictly.
    #[test]
    fn a_state_outside_the_six_is_refused() {
        let path = scratch("authorizations-state");
        let mut library = Library::open(&path).unwrap();
        let odd = Authorization::new("H", KEY, "Phone", PREPARED, "halfway");
        assert!(library.keep_authorization(&odd, &Memory::default()).is_err());
        assert!(library.authorizations("H").is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
