//! Settings ▸ Network: which HTTP proxy a tunnel goes through.
//!
//! Only a tunnel's WebSocket is proxied. An SSH connection to an address
//! goes where `ssh` would send it, and `ssh` reads no proxy variables.
//!
//! Automatic is what the rest of this account's tools would use: the
//! `https_proxy` family when it is set (curl's rules, `cordis_tunnel`), and
//! otherwise the system's HTTPS proxy. Manual is one proxy for everything.
//! None goes direct. Kept in `network.json`, beside the window's file.

use cordis_tunnel::{ProxyRules, ProxyServer};
use serde_json::{Value, json};

/// How a tunnel finds its proxy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Proxy {
    #[default]
    Automatic,
    /// What was typed, kept as typed so a half-written address survives.
    Manual(String),
    Off,
}

impl Proxy {
    pub const LABELS: [&'static str; 3] = ["Automatic", "Manual", "None"];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Automatic => Self::LABELS[0],
            Self::Manual(_) => Self::LABELS[1],
            Self::Off => Self::LABELS[2],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub proxy: Proxy,
    /// Which SSH client logs in; `None` until a person chooses, which is
    /// the system's OpenSSH when this machine has one ([`Engine::chosen`]).
    pub ssh: Option<crate::openssh::Engine>,
    /// Whether an `ssh` typed in a terminal here is given the password and
    /// the code saved for its host (`terminal_ssh`).
    pub fill: bool,
}

impl Default for Network {
    fn default() -> Self {
        Self { proxy: Proxy::default(), ssh: None, fill: true }
    }
}

/// Where a choice of proxy came from, for the page to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Environment,
    System,
    Manual,
}

impl Network {
    pub fn load() -> Self {
        path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    pub fn parse(text: &str) -> Self {
        let value: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let proxy = match value["proxy"].as_str() {
            Some("manual") => {
                Proxy::Manual(value["address"].as_str().unwrap_or_default().to_owned())
            }
            Some("none") => Proxy::Off,
            _ => Proxy::Automatic,
        };
        let ssh = value["ssh"].as_str().and_then(crate::openssh::Engine::from_key);
        let fill = value["fill"].as_bool().unwrap_or(true);
        Self { proxy, ssh, fill }
    }

    pub fn to_json(&self) -> String {
        let mut value = match &self.proxy {
            Proxy::Automatic => json!({"proxy": "automatic"}),
            Proxy::Manual(address) => json!({"proxy": "manual", "address": address}),
            Proxy::Off => json!({"proxy": "none"}),
        };
        if let Some(engine) = self.ssh {
            value["ssh"] = json!(engine.key());
        }
        if !self.fill {
            value["fill"] = json!(false);
        }
        value.to_string()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = path().ok_or("The settings folder is unavailable.")?;
        crate::storage::write_atomically(&path, self.to_json().as_bytes())
            .map_err(|error| error.to_string())
    }

    /// The proxy a TLS connection to `host` goes through, and where that
    /// choice came from; `Ok(None)` is direct. A manual address that is not
    /// an `http://` proxy is an error, not a reason to go direct.
    pub fn proxy_for(
        &self,
        host: &str,
        environment: &ProxyRules,
        system: &dyn Fn() -> ProxyRules,
    ) -> Result<Option<(ProxyServer, Source)>, String> {
        match &self.proxy {
            Proxy::Off => Ok(None),
            Proxy::Manual(address) => ProxyServer::parse(address)
                .map(|server| Some((server, Source::Manual)))
                .map_err(|error| error.to_string()),
            Proxy::Automatic => {
                // Set at all, the variables decide — `no_proxy` included —
                // as they do for curl; the system's setting is not consulted.
                if environment.https.is_some() || environment.all.is_some() {
                    return Ok(environment
                        .for_target(true, host)
                        .cloned()
                        .map(|server| (server, Source::Environment)));
                }
                Ok(system().for_target(true, host).cloned().map(|server| (server, Source::System)))
            }
        }
    }
}

fn path() -> Option<std::path::PathBuf> {
    crate::storage::support_dir().map(|dir| dir.join("network.json"))
}

/// The system's HTTPS proxy, as `scutil --proxy` reports it on a Mac.
/// Elsewhere none: there the variables are what tools read.
pub fn system_rules() -> ProxyRules {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/sbin/scutil")
            .arg("--proxy")
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| scutil_rules(&String::from_utf8_lossy(&output.stdout)))
            .unwrap_or_default()
    }
    #[cfg(not(target_os = "macos"))]
    {
        ProxyRules::default()
    }
}

/// `scutil --proxy`'s dictionary: `HTTPSEnable`, `HTTPSProxy`,
/// `HTTPSPort` and `ExceptionsList`. An exception written `*.example` is a
/// suffix, as `no_proxy` writes it; `<local>` is left to the system.
pub fn scutil_rules(text: &str) -> ProxyRules {
    let mut enabled = false;
    let (mut host, mut port) = (None::<String>, None::<u16>);
    let mut bypass = Vec::new();
    let mut in_exceptions = false;
    for line in text.lines().map(str::trim) {
        if in_exceptions {
            if line.starts_with('}') {
                in_exceptions = false;
            } else if let Some((_, entry)) = line.split_once(" : ") {
                let entry = entry.trim();
                if !entry.starts_with('<') {
                    bypass.push(entry.trim_start_matches('*').to_owned());
                }
            }
            continue;
        }
        let Some((key, value)) = line.split_once(" : ") else { continue };
        match key.trim() {
            "HTTPSEnable" => enabled = value.trim() == "1",
            "HTTPSProxy" => host = Some(value.trim().to_owned()),
            "HTTPSPort" => port = value.trim().parse().ok(),
            "ExceptionsList" => in_exceptions = true,
            _ => {}
        }
    }
    let https =
        enabled.then_some(host).flatten().filter(|host| !host.is_empty()).and_then(|host| {
            ProxyServer::parse(&format!("http://{host}:{}", port.unwrap_or(443))).ok()
        });
    ProxyRules { https, bypass, ..ProxyRules::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYSTEM: &str = "<dictionary> {\n  ExceptionsList : <array> {\n    0 : 127.0.0.1\n    1 : *.local\n    2 : <local>\n    3 : 10.0.0.0/8\n  }\n  HTTPSEnable : 1\n  HTTPSPort : 3128\n  HTTPSProxy : proxy.lab\n  HTTPEnable : 0\n}\n";

    fn none() -> ProxyRules {
        ProxyRules::default()
    }

    #[test]
    fn the_choice_survives_being_written_and_read() {
        use crate::openssh::Engine;
        for proxy in [Proxy::Automatic, Proxy::Manual("http://p:3128".into()), Proxy::Off] {
            for ssh in [None, Some(Engine::OpenSsh), Some(Engine::BuiltIn)] {
                for fill in [true, false] {
                    let network = Network { proxy: proxy.clone(), ssh, fill };
                    assert_eq!(Network::parse(&network.to_json()), network);
                }
            }
        }
        // A file from before the choice existed: nothing chosen yet.
        assert_eq!(Network::parse(r#"{"proxy":"none"}"#).ssh, None);
        assert!(Network::parse(r#"{"proxy":"none"}"#).fill);
        assert_eq!(Network::parse("not json"), Network::default());
    }

    #[test]
    fn the_system_proxy_is_read_with_its_exceptions() {
        let rules = scutil_rules(SYSTEM);
        let https = rules.https.clone().unwrap();
        assert_eq!((https.host.as_str(), https.port), ("proxy.lab", 3128));
        assert!(rules.for_target(true, "printer.local").is_none());
        assert!(rules.for_target(true, "10.1.2.3").is_none());
        assert!(rules.for_target(true, "box.example.org").is_some());
        assert!(
            scutil_rules(&SYSTEM.replace("HTTPSEnable : 1", "HTTPSEnable : 0")).https.is_none()
        );
    }

    #[test]
    fn automatic_takes_the_variables_when_set_and_the_system_otherwise() {
        let network = Network::default();
        let system = || scutil_rules(SYSTEM);
        let (server, source) =
            network.proxy_for("box.example.org", &none(), &system).unwrap().unwrap();
        assert_eq!((server.host.as_str(), source), ("proxy.lab", Source::System));

        let environment = ProxyRules::from_lookup(|name| match name {
            "https_proxy" => Some("http://env.lab:8080".into()),
            "no_proxy" => Some(".example.org".into()),
            _ => None,
        });
        let (server, source) =
            network.proxy_for("box.other.org", &environment, &system).unwrap().unwrap();
        assert_eq!((server.host.as_str(), source), ("env.lab", Source::Environment));
        // The variables bypass it: direct, not the system's proxy instead.
        assert_eq!(network.proxy_for("box.example.org", &environment, &system), Ok(None));
    }

    #[test]
    fn manual_is_one_proxy_and_a_bad_address_is_said() {
        let manual = Network {
            proxy: Proxy::Manual("http://me:pw@p.lab:3128".into()),
            ..Network::default()
        };
        let (server, source) = manual.proxy_for("x", &none(), &none).unwrap().unwrap();
        assert_eq!((server.describe(), source), ("p.lab:3128".to_owned(), Source::Manual));
        let bad = Network { proxy: Proxy::Manual("socks5://p.lab".into()), ..Network::default() };
        assert!(bad.proxy_for("x", &none(), &none).is_err());
        assert_eq!(
            Network { proxy: Proxy::Off, ..Network::default() }
                .proxy_for("x", &none(), &|| scutil_rules(SYSTEM)),
            Ok(None)
        );
    }
}
