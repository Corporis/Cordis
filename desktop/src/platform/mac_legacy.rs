//! What the SwiftUI Mac app left in this account: its defaults and the
//! faces it imported. Read, never written; each comes over once.

use std::collections::{BTreeMap, BTreeSet};

use objc2::rc::Retained;
use objc2_foundation::{NSBundle, NSString, NSUserDefaults};

pub fn legacy_key_bindings(scope: &str) -> tether_desktop::keys::KeyBindings {
    let defaults = NSUserDefaults::standardUserDefaults();
    let read = |key| defaults.dataForKey(&NSString::from_str(key)).map(|data| data.to_vec());
    tether_desktop::keys::legacy_bindings(
        read("keyBindings.sync.v1").as_deref(),
        read("keyBindings.v1").as_deref(),
        scope,
    )
}

pub(crate) fn inherit_plugin_preferences(
    store: &mut tether_desktop::plugins::Store,
    plugins: &[std::sync::Arc<dyn tether_plugin::Plugin>],
) -> std::io::Result<()> {
    store.inherit_legacy(plugins, || {
        let defaults = NSUserDefaults::standardUserDefaults();
        let disabled: BTreeSet<_> = defaults
            .stringArrayForKey(&NSString::from_str("disabledPlugins"))
            .into_iter()
            .flat_map(|ids| ids.to_vec())
            .map(|id| id.to_string())
            .collect();
        let keys = defaults.dictionaryRepresentation().allKeys().to_vec();
        let mut kept = BTreeMap::new();
        for plugin in plugins {
            let id = plugin.metadata().id;
            let prefix = format!("plugin.{id}.");
            for key in &keys {
                if let Some(local) = key.to_string().strip_prefix(&prefix)
                    && let Some(value) = defaults.stringForKey(key)
                {
                    kept.entry(id.clone())
                        .or_insert_with(BTreeMap::new)
                        .insert(local.to_owned(), value.to_string());
                }
            }
        }
        (disabled, kept)
    })
}

/// The Mac app's window, terminal and appearance preferences, for whichever
/// of them this host has never saved, and the faces it imported. A failure
/// is said and launch goes on with what is there.
pub fn adopt_legacy_preferences() {
    use tether_desktop::quick::Preferences;
    let stored = Preferences::stored_text();
    let stored = match stored {
        Ok(text) => text,
        Err(error) => {
            eprintln!("tether-desktop: preferences not carried over: {error}");
            return;
        }
    };
    let Some(defaults) = mac_app_defaults() else {
        eprintln!(
            "tether-desktop: preferences not carried over: {MAC_APP}'s defaults are unavailable"
        );
        return;
    };
    if let Some(adopted) = tether_desktop::legacy::adopt(stored.as_deref(), &defaults)
        && let Err(error) = adopted.try_save()
    {
        eprintln!("tether-desktop: preferences not carried over: {error}");
    }
    adopt_fonts();
}

/// The Mac app's bundle identifier: the defaults domain and the folder its
/// settings are carried over from. `scripts/signing.sh`'s, the same override.
const MAC_APP: &str = match option_env!("TETHER_BUNDLE_ID") {
    Some(id) => id,
    None => "Roy-Kid.Tether",
};

/// The Mac app's defaults. Its own when this is that bundle; its domain by
/// name otherwise — a build run from `cargo`, which has no bundle and would
/// otherwise read an empty domain of its own and carry nothing over.
fn mac_app_defaults() -> Option<Kept> {
    let ours = NSBundle::mainBundle().bundleIdentifier();
    if ours.is_some_and(|id| *id == *NSString::from_str(MAC_APP)) {
        return Some(Kept(NSUserDefaults::standardUserDefaults()));
    }
    let suite = NSString::from_str(MAC_APP);
    use objc2::AnyThread as _;
    NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&suite)).map(Kept)
}

/// `TerminalFonts` kept imports under Application Support, in a folder
/// named for the Mac app's bundle identifier.
fn adopt_fonts() {
    let (Some(data), Some(ours)) = (dirs::data_dir(), tether_desktop::appearance::fonts_dir())
    else {
        return;
    };
    let theirs = data.join(MAC_APP).join("TerminalFonts");
    if theirs == ours {
        return;
    }
    if let Err(error) = tether_desktop::appearance::adopt_fonts(&theirs, &ours) {
        eprintln!("tether-desktop: imported fonts not carried over: {error}");
    }
}

struct Kept(Retained<NSUserDefaults>);

impl Kept {
    fn has(&self, key: &NSString) -> bool {
        self.0.objectForKey(key).is_some()
    }
}

impl tether_desktop::legacy::Defaults for Kept {
    fn flag(&self, key: &str) -> Option<bool> {
        let key = NSString::from_str(key);
        self.has(&key).then(|| self.0.boolForKey(&key))
    }

    fn number(&self, key: &str) -> Option<f64> {
        let key = NSString::from_str(key);
        self.has(&key).then(|| self.0.doubleForKey(&key))
    }

    fn text(&self, key: &str) -> Option<String> {
        self.0.stringForKey(&NSString::from_str(key)).map(|text| text.to_string())
    }
}
