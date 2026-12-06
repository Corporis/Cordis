//! `ConfigImport.plan`: what a quiet read does with each stanza, from what
//! the file says, what the library says and what the file said last time.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Value, json};

use crate::library::text;
use crate::ssh_config::Entry;

/// What a host is as far as both the file and the library can say it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
    pub name: String,
    pub host_name: String,
    pub user: String,
    pub port: u16,
}

impl Face {
    pub(super) fn of_entry(entry: &Entry, default_user: &str) -> Self {
        Self {
            name: entry.alias.clone(),
            host_name: entry.host_name.clone(),
            user: entry.user.clone().unwrap_or_else(|| default_user.to_owned()),
            port: entry.port.unwrap_or(22),
        }
    }

    pub(super) fn of_profile(profile: &Value) -> Self {
        Self {
            name: text(profile, "label"),
            host_name: text(profile, "hostname"),
            user: text(profile, "username"),
            port: profile["port"].as_u64().and_then(|p| u16::try_from(p).ok()).unwrap_or(22),
        }
    }

    pub(super) fn of_json(value: &Value) -> Option<Self> {
        Some(Self {
            name: value["name"].as_str()?.to_owned(),
            host_name: value["hostName"].as_str()?.to_owned(),
            user: value["user"].as_str()?.to_owned(),
            port: value["port"].as_u64().and_then(|p| u16::try_from(p).ok())?,
        })
    }

    pub(super) fn json(&self) -> Value {
        json!({"name": self.name, "hostName": self.host_name, "user": self.user, "port": self.port})
    }

    /// The same machine and account, whatever it is called.
    pub(super) fn same_address(&self, other: &Face) -> bool {
        self.host_name == other.host_name && self.user == other.user && self.port == other.port
    }
}

/// Which library host a stanza became, and what the stanza said when last read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub id: String,
    pub file: String,
    pub seen: Option<Face>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Not in the library yet: add it.
    Add(Entry),
    /// The stanza was edited: its host takes what it says now.
    Take { entry: Entry, id: String, replacing: Option<String> },
    /// Linked; the library's host stands as it is.
    Keep { entry: Entry, id: String },
    /// The link no longer means anything.
    Forget(String),
}

/// What the plan looks at.
pub struct Input<'a> {
    pub entries: &'a [Entry],
    /// Each file's modification time, as a Swift date.
    pub modified: &'a HashMap<String, f64>,
    pub records: &'a [(String, Value)],
    pub links: &'a BTreeMap<String, Link>,
    pub default_user: &'a str,
}

/// `ConfigImport.plan`: pure, from what the file says, what the library
/// says and what the file said last time.
pub fn plan(input: &Input) -> Vec<Step> {
    let present: BTreeSet<&String> = input.entries.iter().map(|e| &e.alias).collect();
    let mut claimed: BTreeSet<String> = input.links.values().map(|l| l.id.clone()).collect();
    let mut gone: BTreeMap<String, Link> = input
        .links
        .iter()
        .filter(|(alias, _)| !present.contains(alias))
        .map(|(a, l)| (a.clone(), l.clone()))
        .collect();
    let mut steps = Vec::new();

    for entry in input.entries {
        let face = Face::of_entry(entry, input.default_user);
        if let Some(link) = input.links.get(&entry.alias) {
            steps.extend(linked(entry, &face, link, input, &mut claimed));
            continue;
        }
        // A name changed in the file: the stanza that left the same file with
        // the same address is this one, renamed.
        let renamed = gone.iter().find(|(_, link)| {
            Some(&link.file) == entry.file.as_ref()
                && record_of(input, &link.id).is_some_and(|r| {
                    !deleted(r) && Face::of_profile(&r["profile"]).same_address(&face)
                })
        });
        if let Some((alias, link)) = renamed.map(|(a, l)| (a.clone(), l.clone())) {
            gone.remove(&alias);
            steps.push(Step::Take { entry: entry.clone(), id: link.id, replacing: Some(alias) });
            continue;
        }
        // The same name another device added is the same host.
        let named = input.records.iter().find(|(id, r)| {
            !deleted(r)
                && r["profile"]["label"].as_str() == Some(&entry.alias)
                && !claimed.contains(id)
        });
        if let Some((id, found)) = named {
            claimed.insert(id.clone());
            steps.push(decide(entry, &face, found, None, input));
            continue;
        }
        steps.push(Step::Add(entry.clone()));
    }
    // A stanza taken out of the file takes nothing out of the library.
    steps.extend(gone.into_keys().map(Step::Forget));
    steps
}

/// The steps for a stanza the library has a link for.
fn linked(
    entry: &Entry,
    face: &Face,
    link: &Link,
    input: &Input,
    claimed: &mut BTreeSet<String>,
) -> Vec<Step> {
    let Some(found) = record_of(input, &link.id).filter(|r| r["vanished"].as_bool() != Some(true))
    else {
        // Its host went with an iCloud reset: the stanza brings it back.
        claimed.remove(&link.id);
        return vec![Step::Forget(entry.alias.clone()), Step::Add(entry.clone())];
    };
    if deleted(found) {
        // Deleted in Cordis: it stays deleted until the stanza is edited.
        if link.seen.as_ref() != Some(face) {
            return vec![Step::Forget(entry.alias.clone()), Step::Add(entry.clone())];
        }
        return Vec::new();
    }
    vec![decide(entry, face, found, link.seen.as_ref(), input)]
}

fn record_of<'a>(input: &Input<'a>, id: &str) -> Option<&'a Value> {
    input.records.iter().find(|(key, _)| key == id).map(|(_, r)| r)
}

fn deleted(record: &Value) -> bool {
    record["deleted"].as_bool() == Some(true)
}

/// Only an edited stanza updates its host; when both changed, the later wins.
fn decide(entry: &Entry, face: &Face, record: &Value, seen: Option<&Face>, input: &Input) -> Step {
    let id = text(&record["profile"], "id");
    let library = Face::of_profile(&record["profile"]);
    let keep = Step::Keep { entry: entry.clone(), id: id.clone() };
    let take = Step::Take { entry: entry.clone(), id, replacing: None };
    if library == *face || seen == Some(face) {
        return keep;
    }
    let library_changed = seen.is_none_or(|seen| *seen != library);
    if !library_changed {
        return take;
    }
    let file_time =
        entry.file.as_ref().and_then(|f| input.modified.get(f)).copied().unwrap_or(f64::MIN);
    let library_time = record["profile"]["modified"].as_f64().unwrap_or(f64::MIN);
    if file_time > library_time { take } else { keep }
}

pub(super) fn step_entry(step: &Step) -> Option<&Entry> {
    match step {
        Step::Add(entry) | Step::Take { entry, .. } | Step::Keep { entry, .. } => Some(entry),
        Step::Forget(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{new_id, shared_record};

    const CONFIG: &str = "/Users/ada/.ssh/config";

    fn entry(alias: &str, host: &str) -> Entry {
        Entry {
            alias: alias.into(),
            host_name: host.into(),
            user: Some("ada".into()),
            port: None,
            identity_file: None,
            file: Some(CONFIG.into()),
            jumps: Vec::new(),
        }
    }

    fn record(label: &str, host: &str, modified: Option<f64>, deleted: bool) -> (String, Value) {
        let id = new_id();
        let mut profile = crate::library::new_profile(&id, label, host, "ada", 22, false);
        match modified {
            Some(m) => profile["modified"] = json!(m),
            None => {
                profile.as_object_mut().unwrap().remove("modified");
            }
        }
        let mut record = shared_record(&profile);
        record["deleted"] = json!(deleted);
        (id, record)
    }

    fn face(host: &str) -> Face {
        Face { name: "lab".into(), host_name: host.into(), user: "ada".into(), port: 22 }
    }

    fn link(record: &(String, Value), seen: Option<Face>) -> BTreeMap<String, Link> {
        BTreeMap::from([("lab".into(), Link { id: record.0.clone(), file: CONFIG.into(), seen })])
    }

    fn plan_of(
        entries: &[Entry],
        records: &[(String, Value)],
        links: &BTreeMap<String, Link>,
        modified: Option<f64>,
    ) -> Vec<Step> {
        let modified: HashMap<String, f64> =
            modified.map(|m| HashMap::from([(CONFIG.to_owned(), m)])).unwrap_or_default();
        plan(&Input { entries, modified: &modified, records, links, default_user: "ada" })
    }

    #[test]
    fn both_changed_the_one_changed_last_wins() {
        let now = 800_000_000.0;
        let older = record("lab", "10.0.0.9", Some(now - 60.0), false);
        let lab = entry("lab", "10.0.0.4");
        let steps = plan_of(
            std::slice::from_ref(&lab),
            std::slice::from_ref(&older),
            &link(&older, Some(face("10.0.0.1"))),
            Some(now),
        );
        assert_eq!(
            steps,
            [Step::Take { entry: lab.clone(), id: older.0.clone(), replacing: None }]
        );
        let newer = record("lab", "10.0.0.9", Some(now), false);
        let steps = plan_of(
            std::slice::from_ref(&lab),
            std::slice::from_ref(&newer),
            &link(&newer, Some(face("10.0.0.1"))),
            Some(now - 60.0),
        );
        assert_eq!(steps, [Step::Keep { entry: lab, id: newer.0 }]);
    }

    #[test]
    fn a_host_deleted_in_cordis_is_not_brought_back_by_its_stanza() {
        let gone = record("lab", "10.0.0.4", None, true);
        let lab = entry("lab", "10.0.0.4");
        assert!(
            plan_of(
                &[lab],
                std::slice::from_ref(&gone),
                &link(&gone, Some(face("10.0.0.4"))),
                None
            )
            .is_empty()
        );
        let edited = entry("lab", "10.0.0.9");
        let steps = plan_of(
            std::slice::from_ref(&edited),
            std::slice::from_ref(&gone),
            &link(&gone, Some(face("10.0.0.4"))),
            None,
        );
        assert_eq!(steps, [Step::Forget("lab".into()), Step::Add(edited)]);
    }

    #[test]
    fn a_host_icloud_removed_comes_back_from_the_file() {
        let mut gone = record("lab", "10.0.0.4", None, true);
        gone.1["vanished"] = json!(true);
        let lab = entry("lab", "10.0.0.4");
        let steps = plan_of(
            std::slice::from_ref(&lab),
            std::slice::from_ref(&gone),
            &link(&gone, Some(face("10.0.0.4"))),
            None,
        );
        assert_eq!(steps, [Step::Forget("lab".into()), Step::Add(lab)]);
    }

    #[test]
    fn a_stanza_taken_out_takes_nothing_out_and_a_rename_is_followed() {
        let lab = record("lab", "10.0.0.4", None, false);
        let renamed = entry("bench", "10.0.0.4");
        let steps = plan_of(
            std::slice::from_ref(&renamed),
            std::slice::from_ref(&lab),
            &link(&lab, Some(face("10.0.0.4"))),
            None,
        );
        assert_eq!(
            steps,
            [Step::Take { entry: renamed, id: lab.0.clone(), replacing: Some("lab".into()) }]
        );
        let steps =
            plan_of(&[], std::slice::from_ref(&lab), &link(&lab, Some(face("10.0.0.4"))), None);
        assert_eq!(steps, [Step::Forget("lab".into())]);
    }
}
