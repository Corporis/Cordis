//! The settings that follow the person's Apple ID: a deleted app, a new Mac
//! or an iPhone finds them in iCloud's key-value store (the Apple services'
//! `SettingsCloud`). `window.json` stays where they live and the desktop its
//! one writer: it hands over each setting it changed, and takes what iCloud
//! brought, through `window.json`'s own reader — a value that does not read
//! there is left as it was.
//!
//! Each setting is one key, by its name in `window.json`, its JSON as text.
//! What only this machine has stays here: where its window was, the
//! summoned size, whether it serves Handoff and its tunnel, and a Windows
//! shell. Shortcuts follow the Apple ID on their own, record by record.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::quick::Preferences;

/// The settings that sync, by their names in `window.json`.
pub const SYNCED: [&str; 11] = [
    "terminal",
    "historyLines",
    "reopenTabs",
    "confirmMultilinePaste",
    "optionAsMeta",
    "keyBar",
    "closeLastTab",
    "close",
    "alwaysOnTop",
    "openLocal",
    "quick",
];

/// The parts of `quick` that are this machine's own: the summoned size.
const QUICK_HERE: [&str; 2] = ["width", "height"];

/// Each synced setting, by name, as its JSON text.
pub type Settings = BTreeMap<String, String>;

/// What `prefs` says of each synced setting.
pub fn synced(prefs: &Preferences) -> Settings {
    let value = prefs.to_value();
    SYNCED
        .iter()
        .filter_map(|name| {
            let mut setting = value.get(*name)?.clone();
            if *name == "quick"
                && let Some(quick) = setting.as_object_mut()
            {
                for here in QUICK_HERE {
                    quick.remove(here);
                }
            }
            Some(((*name).to_owned(), setting.to_string()))
        })
        .collect()
}

/// `prefs` with what `settings` says: a name not synced, or a value that is
/// not JSON, changes nothing, and `window.json`'s reader judges the rest.
pub fn with_synced(prefs: &Preferences, settings: &Settings) -> Preferences {
    let mut value = prefs.to_value();
    for name in SYNCED {
        let Some(setting) = settings.get(name).and_then(|text| serde_json::from_str(text).ok())
        else {
            continue;
        };
        match (name, setting) {
            ("quick", Value::Object(mut quick)) => {
                for here in QUICK_HERE {
                    quick.remove(here);
                }
                if let Some(kept) = value["quick"].as_object_mut() {
                    kept.extend(quick);
                }
            }
            ("quick", _) => {}
            (_, setting) => value[name] = setting,
        }
    }
    Preferences::parsed(&value.to_string()).unwrap_or_else(|| prefs.clone())
}

/// What to hand iCloud: each synced setting `now` holds that differs from
/// what iCloud was last seen to hold (`known`).
pub fn changed(now: &Settings, known: &Settings) -> Settings {
    now.iter()
        .filter(|(name, value)| known.get(*name) != Some(*value))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::Theme;

    fn frosted() -> Preferences {
        let mut prefs = Preferences::default();
        prefs.terminal.theme = Theme::Frosted;
        prefs.terminal.opacity = 75;
        prefs.history_lines = Some(5000);
        prefs.width = Some(900.0);
        prefs.height = Some(500.0);
        prefs.handoff = true;
        prefs
    }

    /// A new install takes the theme and the rest from iCloud, and keeps
    /// what is this machine's own.
    #[test]
    fn a_new_install_takes_the_settings_the_cloud_kept() {
        let cloud = synced(&frosted());
        let here =
            Preferences { width: Some(400.0), height: Some(300.0), ..Preferences::default() };
        let taken = with_synced(&here, &cloud);
        assert_eq!(taken.terminal, frosted().terminal);
        assert_eq!(taken.history_lines, Some(5000));
        assert_eq!(taken.width, Some(400.0), "the summoned size is this machine's");
        assert!(!taken.handoff, "serving Handoff is this machine's");
    }

    #[test]
    fn what_is_this_machines_own_never_leaves_it() {
        let settings = synced(&frosted());
        assert!(!settings.contains_key("handoff") && !settings.contains_key("frame"));
        assert!(!settings["quick"].contains("width"));
        assert!(settings.keys().all(|name| SYNCED.contains(&name.as_str())));
    }

    #[test]
    fn a_value_that_does_not_read_changes_nothing() {
        let prefs = frosted();
        let mut odd = Settings::new();
        odd.insert("terminal".into(), "not json".into());
        odd.insert("handoffTunnel".into(), "\"elsewhere\"".into());
        assert_eq!(with_synced(&prefs, &odd), prefs);
    }

    #[test]
    fn only_what_differs_from_the_cloud_is_handed_over() {
        let known = synced(&Preferences::default());
        let now = synced(&frosted());
        let sent = changed(&now, &known);
        assert!(sent.contains_key("terminal") && sent.contains_key("historyLines"));
        assert!(!sent.contains_key("reopenTabs"));
        assert!(changed(&now, &now).is_empty());
    }
}
