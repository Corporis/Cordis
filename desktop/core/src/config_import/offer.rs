//! What an import from the file would change, shown as a diff before it is made.

use std::collections::BTreeSet;
use std::time::SystemTime;

use serde_json::Value;

use super::Importer;
use super::plan::Face;
use super::profile::jump_ids;
use crate::ssh_config::{Entry, abbreviate};

/// What an import from the file would change (`ConfigurationImport`).
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    /// The file, with the home directory as `~`. Several: the config that included them.
    pub source: String,
    /// When that file was last written; the newest of several.
    pub modified: Option<SystemTime>,
    /// What Import would write over the library, as a unified diff.
    pub diff: String,
    pub names: Vec<String>,
}

impl Importer<'_> {
    /// The offer, or nothing when the file and the library already agree.
    /// `when` writes a time as the person reads it.
    pub fn offer(&self, when: &dyn Fn(SystemTime) -> String) -> Option<Offer> {
        let changes: Vec<(Option<String>, String, String)> = self
            .config
            .entries()
            .into_iter()
            .filter_map(|entry| Some((entry.file.clone(), entry.alias.clone(), self.diff(&entry)?)))
            .collect();
        if changes.is_empty() {
            return None;
        }
        let mut files: Vec<String> = Vec::new();
        for file in changes.iter().filter_map(|(file, _, _)| file.clone()) {
            if !files.contains(&file) {
                files.push(file);
            }
        }
        let time = |file: &String| std::fs::metadata(file).and_then(|m| m.modified()).ok();
        let source = if files.len() == 1 { files[0].clone() } else { self.location_text() };
        let body = if files.len() <= 1 {
            changes.iter().map(|(_, _, hunk)| hunk.as_str()).collect::<Vec<_>>().join("\n")
        } else {
            changes
                .iter()
                .map(|(file, _, hunk)| {
                    let path = abbreviate(file.as_deref().unwrap_or(&self.location_text()));
                    let heading = match file.as_ref().and_then(time) {
                        Some(modified) => format!("{path}  {}", when(modified)),
                        None => path,
                    };
                    format!("{heading}\n{hunk}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        Some(Offer {
            source: abbreviate(&source),
            modified: files.iter().filter_map(time).max(),
            diff: body,
            names: changes.into_iter().map(|(_, name, _)| name).collect(),
        })
    }

    /// One host, as a unified diff of the settings Import would copy.
    fn diff(&self, entry: &Entry) -> Option<String> {
        let limits = self.unsupported(entry).unwrap_or_default();
        let Some(found) = self.matching(entry).filter(|m| !m.deleted) else {
            return Some(self.added(entry, &limits));
        };
        let library = Face::of_profile(&found.record["profile"]);
        let file = Face::of_entry(entry, &self.default_user);
        let mut lines = Vec::new();
        if library.name != file.name {
            lines.push(format!("-Host {}", library.name));
            lines.push(format!("+Host {}", file.name));
        } else {
            lines.push(format!(" Host {}", file.name));
        }
        let mut setting = |keyword: &str, old: Option<String>, new: Option<String>| {
            if old == new {
                return;
            }
            if let Some(old) = old.filter(|o| !o.is_empty()) {
                lines.push(format!("-  {keyword} {old}"));
            }
            if let Some(new) = new.filter(|n| !n.is_empty()) {
                lines.push(format!("+  {keyword} {new}"));
            }
        };
        setting("HostName", Some(library.host_name.clone()), Some(file.host_name.clone()));
        setting("User", Some(library.user.clone()), Some(file.user.clone()));
        let port = |p: u16| (p != 22).then(|| p.to_string());
        setting("Port", port(library.port), port(file.port));
        let links = self.links();
        let new_chain =
            jump_ids(entry, &links).filter(|ids| !ids.is_empty()).map(|_| entry.jumps.join(","));
        setting("ProxyJump", self.chain_of(&found.record), new_chain);
        lines.extend(self.key_lines(&found.record, entry));
        let had: BTreeSet<String> = found.record["profile"]["unsupported"]
            .as_array()
            .map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        for token in had.iter().filter(|t| !limits.contains(t)) {
            lines.push(format!("-  {}", shown_keyword(token)));
        }
        for token in limits.iter().filter(|t| !had.contains(*t)) {
            lines.push(format!("+  {}", shown_keyword(token)));
        }
        lines.iter().any(|l| l.starts_with('+') || l.starts_with('-')).then(|| lines.join("\n"))
    }

    /// A host the library does not have, or one it deleted that this file still names.
    fn added(&self, entry: &Entry, limits: &[String]) -> String {
        let face = Face::of_entry(entry, &self.default_user);
        let mut lines = vec![format!("+Host {}", entry.alias)];
        if face.host_name != entry.alias {
            lines.push(format!("+  HostName {}", face.host_name));
        }
        if !face.user.is_empty() {
            lines.push(format!("+  User {}", face.user));
        }
        if face.port != 22 {
            lines.push(format!("+  Port {}", face.port));
        }
        if let Some(path) = &entry.identity_file {
            lines.push(format!("+  IdentityFile {}", abbreviate(path)));
        }
        let chained = !entry.jumps.is_empty();
        if chained {
            lines.push(format!("+  ProxyJump {}", entry.jumps.join(",")));
        }
        lines.extend(
            limits
                .iter()
                .filter(|t| !(chained && *t == "proxyjump"))
                .map(|t| format!("+  {}", shown_keyword(t))),
        );
        lines.join("\n")
    }

    /// A host's jump hosts as the `ProxyJump` value its labels make.
    fn chain_of(&self, record: &Value) -> Option<String> {
        let labels: Vec<String> = record["profile"]["jumpHosts"]
            .as_array()?
            .iter()
            .filter_map(|id| {
                let record = self.library.record(id.as_str()?)?;
                Some(record["profile"]["label"].as_str()?.to_owned())
            })
            .collect();
        (!labels.is_empty()).then(|| labels.join(","))
    }

    /// IdentityFile lines. A key kept in the keychain is not the file's to
    /// change; `default` is ssh's own key files.
    fn key_lines(&self, record: &Value, entry: &Entry) -> Vec<String> {
        let binding = self.binding_of(record);
        if binding.as_ref().is_some_and(|b| b["secretID"].is_string()) {
            return Vec::new();
        }
        let defaults = binding.as_ref().is_some_and(|b| b["defaultKeys"].as_bool() == Some(true));
        let old = binding.as_ref().and_then(|b| b["keyPath"].as_str().map(abbreviate));
        let new = entry.identity_file.as_deref().map(abbreviate);
        if old == new {
            return if new.is_none() && !defaults {
                vec!["+  IdentityFile default".into()]
            } else {
                Vec::new()
            };
        }
        let mut lines = Vec::new();
        match old {
            Some(old) => lines.push(format!("-  IdentityFile {old}")),
            None if defaults => lines.push("-  IdentityFile default".into()),
            None => {}
        }
        lines.push(format!("+  IdentityFile {}", new.unwrap_or_else(|| "default".into())));
        lines
    }
}

fn shown_keyword(token: &str) -> &str {
    match token {
        "proxyjump" => "ProxyJump",
        "proxycommand" => "ProxyCommand",
        "hostkeyalias" => "HostKeyAlias",
        "canonicalizehostname" => "CanonicalizeHostname",
        "remotecommand" => "RemoteCommand",
        "sessiontype" => "SessionType",
        "match" => "Match",
        other => other,
    }
}

/// `formatted(date: .abbreviated, time: .shortened)`, in this machine's time.
pub fn when(time: SystemTime) -> String {
    let local: chrono::DateTime<chrono::Local> = time.into();
    local.format("%b %-d, %Y at %-I:%M %p").to_string()
}
