//! What the SwiftUI Mac app kept in this account's defaults, carried into
//! this host's preferences once.
//!
//! The way key bindings come over: a preference this host has never saved
//! is read from the Mac app's key, and from the first save on it is this
//! host's own. Only keys the stored file lacks are taken, so nothing a
//! person set here is undone.

use serde_json::{Map, Value, json};

use crate::quick::Preferences;

/// A defaults domain, read by key. `None` when the key was never set.
pub trait Defaults {
    fn flag(&self, key: &str) -> Option<bool>;
    fn number(&self, key: &str) -> Option<f64>;
    fn text(&self, key: &str) -> Option<String>;
}

/// The preferences once the Mac app's fill what `stored` lacks, or `None`
/// when they fill nothing and there is nothing to save. `stored` is the
/// preferences file's text, `None` when there is none.
pub fn adopt(stored: Option<&str>, defaults: &dyn Defaults) -> Option<Preferences> {
    let stored = match stored {
        Some(text) => serde_json::from_str::<Value>(text).ok().filter(Value::is_object)?,
        None => Value::Object(Map::new()),
    };
    let mut merged = stored.clone();
    fill(&mut merged, &legacy(defaults));
    (merged != stored).then(|| Preferences::parse(&merged.to_string()))
}

/// The Mac app's values, in the shape of this host's preferences file.
fn legacy(defaults: &dyn Defaults) -> Value {
    let mut quick = Map::new();
    put(&mut quick, "enabled", defaults.flag("quickTerminal.enabled").map(Value::from));
    put(&mut quick, "autoHide", defaults.flag("quickTerminal.autoHide").map(Value::from));
    put(&mut quick, "menuBar", defaults.flag("quickTerminal.menuBarIcon").map(Value::from));
    let positive = |key| defaults.number(key).filter(|value| *value > 0.0 && value.is_finite());
    if let (Some(width), Some(height)) =
        (positive("quickTerminal.width"), positive("quickTerminal.height"))
    {
        quick.insert("width".into(), json!(width));
        quick.insert("height".into(), json!(height));
    }
    let mut root = Map::new();
    put(&mut root, "quick", (!quick.is_empty()).then_some(Value::Object(quick)));
    put(&mut root, "alwaysOnTop", defaults.flag("window.alwaysOnTop").map(Value::from));
    put(&mut root, "close", defaults.text("closeWindow").map(Value::from));
    put(&mut root, "openLocal", defaults.flag("openLocalAtLaunch").map(Value::from));
    put(&mut root, "closeLastTab", defaults.text("closeLastTab").map(Value::from));
    put(&mut root, "historyLines", history_lines(defaults));
    let terminal = terminal(defaults);
    put(&mut root, "terminal", (!terminal.is_empty()).then_some(Value::Object(terminal)));
    Value::Object(root)
}

/// `sessionHistoryUnlimited` wins over a count, as the Mac app reads them.
fn history_lines(defaults: &dyn Defaults) -> Option<Value> {
    if defaults.flag("sessionHistoryUnlimited") == Some(true) {
        return Some(Value::Null);
    }
    let lines = defaults.number("sessionHistoryLines").filter(|lines| *lines >= 1.0)?;
    Some(json!(lines.round() as u64))
}

fn terminal(defaults: &dyn Defaults) -> Map<String, Value> {
    let whole = |key| {
        defaults.number(key).filter(|value| value.is_finite() && *value >= 0.0).map(f64::round)
    };
    let mut terminal = Map::new();
    put(&mut terminal, "fontPoints", whole("terminalFontSize").map(|size| json!(size as u64)));
    put(&mut terminal, "padding", whole("terminalInset").map(|inset| json!(inset as u64)));
    let vertical = defaults.text("tabLayout").map(|layout| Value::from(layout == "vertical"));
    put(&mut terminal, "verticalTabs", vertical);
    put(&mut terminal, "scheme", defaults.text("appearance").map(Value::from));
    put(&mut terminal, "theme", defaults.text("terminalColorStyle").map(Value::from));
    let opacity = defaults.number("window.backgroundOpacity").filter(|value| value.is_finite());
    put(&mut terminal, "opacity", opacity.map(|value| json!((value * 100.0).round() as u64)));
    put(&mut terminal, "font", defaults.text("terminalFontFamily").map(Value::from));
    put(&mut terminal, "wideFont", defaults.text("terminalWideFontFamily").map(Value::from));
    terminal
}

fn put(map: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        map.insert(key.into(), value);
    }
}

/// Copies into `into` each key of `from` it lacks, object by object.
fn fill(into: &mut Value, from: &Value) {
    let (Value::Object(into), Value::Object(from)) = (into, from) else { return };
    for (key, value) in from {
        match into.get_mut(key) {
            Some(existing) => fill(existing, value),
            None => {
                into.insert(key.clone(), value.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::appearance::{Scheme, TerminalFonts, Theme};
    use crate::quick::CloseWindow;

    #[derive(Default)]
    struct Kept(BTreeMap<&'static str, Value>);

    impl Defaults for Kept {
        fn flag(&self, key: &str) -> Option<bool> {
            self.0.get(key)?.as_bool()
        }
        fn number(&self, key: &str) -> Option<f64> {
            self.0.get(key)?.as_f64()
        }
        fn text(&self, key: &str) -> Option<String> {
            self.0.get(key)?.as_str().map(str::to_owned)
        }
    }

    fn mac_app() -> Kept {
        Kept(BTreeMap::from([
            ("quickTerminal.enabled", json!(false)),
            ("quickTerminal.menuBarIcon", json!(false)),
            ("quickTerminal.width", json!(900.0)),
            ("quickTerminal.height", json!(320.0)),
            ("window.alwaysOnTop", json!(true)),
            ("closeWindow", json!("quit")),
            ("openLocalAtLaunch", json!(false)),
            ("closeLastTab", json!("quit")),
            ("sessionHistoryLines", json!(1000)),
            ("terminalFontSize", json!(15.0)),
            ("terminalInset", json!(8.0)),
            ("tabLayout", json!("vertical")),
            ("appearance", json!("dark")),
            ("terminalColorStyle", json!("frosted")),
            ("window.backgroundOpacity", json!(0.75)),
            ("terminalFontFamily", json!("JetBrainsMono-Regular")),
            ("terminalWideFontFamily", json!("PingFang SC")),
        ]))
    }

    #[test]
    fn a_first_launch_takes_every_preference_the_mac_app_kept() {
        let prefs = adopt(None, &mac_app()).expect("something to carry over");
        assert!(!prefs.enabled && prefs.auto_hide && !prefs.menu_bar && prefs.always_on_top);
        assert_eq!(prefs.summoned_size(), Some((900.0, 320.0)));
        assert_eq!(prefs.close, CloseWindow::Quit);
        assert!(!prefs.open_local);
        assert!(prefs.quit_after_last_tab);
        assert_eq!(prefs.history_lines, Some(1000));
        let terminal = prefs.terminal;
        assert_eq!((terminal.font_points, terminal.padding), (15, 8));
        assert!(terminal.vertical_tabs);
        assert_eq!((terminal.scheme, terminal.theme), (Scheme::Dark, Theme::Frosted));
        assert_eq!(terminal.opacity, 75);
        assert_eq!(prefs.fonts, TerminalFonts::new("JetBrainsMono-Regular", "system"));
    }

    #[test]
    fn what_this_host_saved_is_kept_and_a_second_launch_has_nothing_to_take() {
        let mine = Preferences { open_local: true, history_lines: None, ..Preferences::default() };
        let stored = mine.to_json();
        assert_eq!(adopt(Some(&stored), &mac_app()), None);
        // An older file without the appearance keys takes only those.
        let older = r#"{"openLocal":true,"historyLines":null,"terminal":{"fontPoints":11}}"#;
        let prefs = adopt(Some(older), &mac_app()).expect("the new keys");
        assert!(prefs.open_local);
        assert_eq!(prefs.history_lines, None);
        assert_eq!(prefs.terminal.font_points, 11);
        assert_eq!(prefs.terminal.theme, Theme::Frosted);
        assert_eq!(adopt(Some(&prefs.to_json()), &mac_app()), None);
    }

    #[test]
    fn nothing_kept_is_nothing_to_save_and_unlimited_history_wins() {
        assert_eq!(adopt(None, &Kept::default()), None);
        assert_eq!(adopt(Some("[]"), &mac_app()), None);
        let unlimited = Kept(BTreeMap::from([
            ("sessionHistoryUnlimited", json!(true)),
            ("sessionHistoryLines", json!(500)),
            ("quickTerminal.width", json!(900.0)),
        ]));
        let prefs = adopt(None, &unlimited).expect("history");
        assert_eq!(prefs.history_lines, None);
        // A size needs both edges.
        assert_eq!(prefs.summoned_size(), None);
    }
}
