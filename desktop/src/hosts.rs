//! The host library: the Mac `Host` and `HostStore`, read.
//!
//! On a Mac the library is the app's own: `identity.sqlite` under
//! Application Support, one JSON snapshot per account scope, the active one
//! named by `active-account`. This host reads it and never writes it, so
//! both apps list the same hosts; editing is the Mac app's until the
//! library moves here. This machine is always first.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// The Mac `Host.localID`.
pub const LOCAL_ID: &str = "10CA1005-0000-4000-A000-000000000001";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Host {
    pub id: String,
    pub label: String,
    pub hostname: String,
    pub port: u16,
    pub username: String,
    /// An `IdentityFile` bound on this device.
    pub key_path: Option<String>,
    /// A key kept in this device's keychain (`credentialSecretID`); offered alone.
    pub key_secret: Option<String>,
    /// Logs in as `ssh` does here with no `IdentityFile`: the default key files.
    pub default_keys: bool,
    /// The keychain item holding this host's saved password (`passwordID`).
    pub password_id: String,
    /// The one-time-code seed on this device, and the prompt it answers.
    pub otp: Option<Otp>,
    /// Hops this host is reached through. Not dialled yet, as on a Mac.
    pub jumps: Vec<String>,
    /// `connectionProblem`: a conflict the Mac app has to resolve first.
    pub problem: Option<String>,
}

/// A TOTP seed kept in this device's keychain, for exactly one prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Otp {
    pub secret: String,
    pub prompt: String,
}

impl Host {
    pub fn local() -> Self {
        Self {
            id: LOCAL_ID.into(),
            label: "localhost".into(),
            hostname: String::new(),
            port: 22,
            username: String::new(),
            key_path: None,
            key_secret: None,
            default_keys: true,
            password_id: LOCAL_ID.into(),
            otp: None,
            jumps: Vec::new(),
            problem: None,
        }
    }

    pub fn is_local(&self) -> bool {
        self.id == LOCAL_ID
    }

    /// The trimmed label, or the hostname.
    pub fn display_name(&self) -> String {
        let label = self.label.trim();
        if label.is_empty() { self.hostname.clone() } else { label.to_owned() }
    }

    /// `user@host`, with `:port` only when it is not 22.
    pub fn address(&self) -> String {
        let at = if self.username.is_empty() {
            self.hostname.clone()
        } else {
            format!("{}@{}", self.username, self.hostname)
        };
        if self.port == 22 { at } else { format!("{at}:{}", self.port) }
    }

    /// What this host needs that cannot be dialled yet (`connectionProblem`).
    pub fn route_problem(&self) -> Option<String> {
        self.problem.clone().or_else(|| {
            (!self.jumps.is_empty()).then(|| {
                "This route requires an SSH transport that is not available on this device."
                    .to_owned()
            })
        })
    }
}

/// Where the Mac app keeps its library on this machine.
pub fn library_path() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("Tether").join("identity.sqlite"))
}

/// The library's hosts, by label. A missing library is an error the caller
/// treats as an empty one.
pub fn load(path: &Path) -> Result<Vec<Host>, String> {
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let db = rusqlite::Connection::open_with_flags(path, flags).map_err(|e| e.to_string())?;
    let read = |scope: &str| -> Result<Option<Vec<u8>>, String> {
        let mut statement =
            db.prepare("SELECT value FROM state WHERE scope = ?1").map_err(|e| e.to_string())?;
        let mut rows = statement.query([scope]).map_err(|e| e.to_string())?;
        match rows.next().map_err(|e| e.to_string())? {
            Some(row) => Ok(Some(row.get::<_, Vec<u8>>(0).map_err(|e| e.to_string())?)),
            None => Ok(None),
        }
    };
    let Some(active) = read("active-account")? else { return Ok(Vec::new()) };
    let scope: String = serde_json::from_slice(&active).map_err(|e| e.to_string())?;
    let Some(snapshot) = read(&scope)? else { return Ok(Vec::new()) };
    let snapshot: Value = serde_json::from_slice(&snapshot).map_err(|e| e.to_string())?;
    Ok(hosts(&snapshot))
}

/// The hosts in one `IdentitySnapshot` (`HostStore.rebuildHosts`). Swift
/// writes a dictionary keyed by UUID as `[key, value, key, value, …]`;
/// bindings are keyed by credential, passwords by host.
pub fn hosts(snapshot: &Value) -> Vec<Host> {
    let pairs = |field: &str| -> Vec<(String, Value)> {
        snapshot[field]
            .as_array()
            .map(|list| {
                list.chunks(2)
                    .filter_map(|pair| {
                        Some((pair.first()?.as_str()?.to_owned(), pair.get(1)?.clone()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let bindings = pairs("bindings");
    let passwords = pairs("passwordBindings");
    let binding = |credential: &Value| -> Option<Value> {
        let id = credential["id"].as_str()?;
        bindings.iter().find(|(key, _)| key == id).map(|(_, binding)| binding.clone())
    };
    let text_of = |value: &Value| value.as_str().filter(|text| !text.is_empty()).map(str::to_owned);
    let mut hosts: Vec<Host> = pairs("records")
        .into_iter()
        .filter(|(_, record)| !record["deleted"].as_bool().unwrap_or(false))
        .filter_map(|(_, record)| {
            let profile = &record["profile"];
            let text = |key: &str| profile[key].as_str().unwrap_or_default().to_owned();
            let id = text("id");
            let hostname = text("hostname");
            if id.is_empty() || hostname.is_empty() {
                return None;
            }
            let authentication = &profile["authentication"];
            let primary = binding(&authentication["primary"]);
            let otp = binding(&authentication["otp"]).and_then(|seed| {
                Some(Otp {
                    secret: text_of(&seed["secretID"])?,
                    prompt: text_of(&authentication["otpPrompt"])?,
                })
            });
            let jumps = profile["jumpHosts"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .map(|hop| {
                            hop.as_str().map(str::to_owned).unwrap_or_else(|| hop.to_string())
                        })
                        .collect()
                })
                .unwrap_or_default();
            let conflicted =
                record["conflicts"].as_object().is_some_and(|conflicts| !conflicts.is_empty());
            Some(Host {
                password_id: passwords
                    .iter()
                    .find(|(host, _)| *host == id)
                    .and_then(|(_, item)| text_of(item))
                    .unwrap_or_else(|| id.clone()),
                id,
                label: text("label"),
                hostname,
                port: profile["port"]
                    .as_u64()
                    .and_then(|port| u16::try_from(port).ok())
                    .unwrap_or(22),
                username: text("username"),
                key_path: primary.as_ref().and_then(|binding| text_of(&binding["keyPath"])),
                key_secret: primary.as_ref().and_then(|binding| text_of(&binding["secretID"])),
                default_keys: primary
                    .as_ref()
                    .is_some_and(|binding| binding["defaultKeys"].as_bool() == Some(true)),
                otp,
                jumps,
                problem: conflicted.then(|| "Resolve configuration conflict".to_owned()),
            })
        })
        .collect();
    hosts.sort_by_key(|host| natural(&host.label));
    hosts
}

/// Case-insensitive, with runs of digits compared as numbers: `web2` before `web10`.
fn natural(text: &str) -> Vec<(u8, String, u64)> {
    let mut keys = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() {
            let mut digits = String::new();
            while let Some(&d) = chars.peek().filter(|d| d.is_ascii_digit()) {
                digits.push(d);
                chars.next();
            }
            keys.push((0, String::new(), digits.parse().unwrap_or(u64::MAX)));
        } else {
            keys.push((1, c.to_lowercase().collect(), 0));
            chars.next();
        }
    }
    keys
}

/// `SSHConfig` default identities, in OpenSSH's order, that exist.
pub fn default_keys(home: &Path) -> Vec<PathBuf> {
    ["id_rsa", "id_ecdsa", "id_ecdsa_sk", "id_ed25519", "id_ed25519_sk", "id_dsa"]
        .iter()
        .map(|name| home.join(".ssh").join(name))
        .filter(|path| path.is_file())
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn snapshot() -> Value {
        json!({
            "records": [
                "A", {"deleted": false, "conflicts": {}, "profile": {"id": "A", "label": "web10", "hostname": "w10.example", "port": 22, "username": "ada", "jumpHosts": [],
                      "authentication": {"primary": {"id": "KA"}, "otp": {"id": "OA"}, "otpPrompt": "Verification code: "}}},
                "B", {"deleted": false, "profile": {"id": "B", "label": "", "hostname": "Web2.example", "port": 2222, "username": "ada", "jumpHosts": ["bastion"],
                      "authentication": {"primary": {"id": "KB"}}}},
                "C", {"deleted": true, "profile": {"id": "C", "label": "gone", "hostname": "x", "port": 22, "username": "u", "jumpHosts": []}},
                "D", {"deleted": false, "conflicts": {"label": 1}, "profile": {"id": "D", "label": "web2", "hostname": "d", "port": 22, "username": "u", "jumpHosts": [],
                      "authentication": {"primary": {"id": "KD"}}}}
            ],
            "bindings": ["KA", {"credentialID": "KA", "keyPath": "~/.ssh/work"}, "OA", {"credentialID": "OA", "secretID": "S1"},
                         "KB", {"credentialID": "KB", "secretID": "S2"}, "KD", {"credentialID": "KD", "defaultKeys": true}],
            "passwordBindings": ["A", "P1"]
        })
    }

    #[test]
    fn the_library_lists_live_hosts_by_label_with_their_credentials() {
        let hosts = hosts(&snapshot());
        // By label, digits as numbers; an empty label first.
        assert_eq!(hosts.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), ["B", "D", "A"]);
        let (b, d, a) = (&hosts[0], &hosts[1], &hosts[2]);
        assert_eq!(a.key_path.as_deref(), Some("~/.ssh/work"));
        assert_eq!(a.password_id, "P1");
        assert_eq!(a.otp, Some(Otp { secret: "S1".into(), prompt: "Verification code: ".into() }));
        assert_eq!(b.key_secret.as_deref(), Some("S2"));
        assert_eq!(b.password_id, "B");
        assert!(d.default_keys);
        assert_eq!(b.address(), "ada@Web2.example:2222");
        assert_eq!(a.address(), "ada@w10.example");
        assert!(b.route_problem().is_some());
        assert_eq!(d.route_problem().as_deref(), Some("Resolve configuration conflict"));
        assert!(a.route_problem().is_none());
    }

    #[test]
    fn the_library_file_is_read_through_its_active_scope() {
        let dir = std::env::temp_dir().join(format!("tether-library-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("identity.sqlite");
        let _ = std::fs::remove_file(&path);
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute("CREATE TABLE state (scope TEXT PRIMARY KEY, value BLOB NOT NULL)", []).unwrap();
        db.execute("INSERT INTO state VALUES ('active-account', ?1)", [b"\"local\"".to_vec()])
            .unwrap();
        db.execute(
            "INSERT INTO state VALUES ('local', ?1)",
            [serde_json::to_vec(&snapshot()).unwrap()],
        )
        .unwrap();
        drop(db);
        assert_eq!(load(&path).unwrap().len(), 3);
        assert!(load(&dir.join("missing.sqlite")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn this_machine_is_named_localhost() {
        let local = Host::local();
        assert!(local.is_local());
        assert_eq!(local.display_name(), "localhost");
    }
}
