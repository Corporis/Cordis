//! A `Panel` as the JSON a page sends with `panel.set`.
//!
//! Unknown keys and unknown item types reject the whole panel. The chrome
//! still draws it; this only converts.

use serde_json::{Map, Value};
use tether_ui::Tone;
use tether_ui::panel::{Empty, Item, Panel, TextStyle};

const MAX_TOOLBAR: usize = 12;
const MAX_ROWS: usize = 256;
const MAX_ITEMS: usize = 16;
const MAX_TEXT: usize = 1024;
const MAX_ID: usize = 128;

pub(crate) fn parse(value: &Value) -> Result<Panel, ()> {
    let Some(map) = value.as_object() else { return Err(()) };
    if !only(map, &["toolbar", "rows", "empty"]) {
        return Err(());
    }
    let toolbar = match map.get("toolbar") {
        None => Vec::new(),
        Some(value) => items(value, MAX_TOOLBAR)?,
    };
    let rows = match map.get("rows") {
        None => Vec::new(),
        Some(Value::Array(rows)) if rows.len() <= MAX_ROWS => {
            let mut parsed = Vec::with_capacity(rows.len());
            for row in rows {
                parsed.push(items(row, MAX_ITEMS)?);
            }
            parsed
        }
        Some(_) => return Err(()),
    };
    let empty = match map.get("empty") {
        None => None,
        Some(Value::Object(empty)) => Some(empty_mark(empty)?),
        Some(_) => return Err(()),
    };
    Ok(Panel { toolbar, rows, empty })
}

fn items(value: &Value, cap: usize) -> Result<Vec<Item>, ()> {
    let Some(items) = value.as_array() else { return Err(()) };
    if items.len() > cap {
        return Err(());
    }
    items.iter().map(item).collect()
}

fn item(value: &Value) -> Result<Item, ()> {
    let Some(map) = value.as_object() else { return Err(()) };
    let kind = map.get("type").and_then(Value::as_str).ok_or(())?;
    match kind {
        "text" => text_item(map),
        "symbol" => symbol_item(map),
        "button" => button_item(map),
        "busy" if only(map, &["type"]) => Ok(Item::Busy),
        "spacer" if only(map, &["type"]) => Ok(Item::Spacer),
        _ => Err(()),
    }
}

fn text_item(map: &Map<String, Value>) -> Result<Item, ()> {
    if !only(map, &["type", "text", "style", "press", "help"]) {
        return Err(());
    }
    let text = bounded(map.get("text").and_then(Value::as_str).ok_or(())?, MAX_TEXT)?;
    let style = match map.get("style").and_then(Value::as_str).unwrap_or("body") {
        "body" => TextStyle::Body,
        "mono" => TextStyle::Mono,
        "subtle" => TextStyle::Subtle,
        _ => return Err(()),
    };
    let press = optional(map, "press", MAX_ID)?;
    let help = optional(map, "help", MAX_TEXT)?;
    Ok(Item::Text { text, style, press, help })
}

fn symbol_item(map: &Map<String, Value>) -> Result<Item, ()> {
    if !only(map, &["type", "name", "tone", "help"]) {
        return Err(());
    }
    let name = bounded(map.get("name").and_then(Value::as_str).ok_or(())?, MAX_ID)?;
    let tone = match map.get("tone").and_then(Value::as_str).unwrap_or("secondary") {
        "secondary" => Tone::Secondary,
        "warning" => Tone::Warning,
        "danger" => Tone::Danger,
        _ => return Err(()),
    };
    let help = optional(map, "help", MAX_TEXT)?;
    Ok(Item::Symbol { name, tone, help })
}

fn button_item(map: &Map<String, Value>) -> Result<Item, ()> {
    if !only(map, &["type", "id", "symbol", "help", "enabled"]) {
        return Err(());
    }
    let id = bounded(map.get("id").and_then(Value::as_str).ok_or(())?, MAX_ID)?;
    if id.is_empty() {
        return Err(());
    }
    let symbol = bounded(map.get("symbol").and_then(Value::as_str).ok_or(())?, MAX_ID)?;
    let help = bounded(map.get("help").and_then(Value::as_str).unwrap_or(""), MAX_TEXT)?;
    let enabled = match map.get("enabled") {
        None => true,
        Some(Value::Bool(on)) => *on,
        Some(_) => return Err(()),
    };
    Ok(Item::Button { id, symbol, help, enabled })
}

fn empty_mark(map: &Map<String, Value>) -> Result<Empty, ()> {
    if !only(map, &["title", "symbol"]) {
        return Err(());
    }
    Ok(Empty {
        title: bounded(map.get("title").and_then(Value::as_str).ok_or(())?, MAX_TEXT)?,
        symbol: bounded(map.get("symbol").and_then(Value::as_str).ok_or(())?, MAX_ID)?,
    })
}

fn only(map: &Map<String, Value>, keys: &[&str]) -> bool {
    map.keys().all(|key| keys.contains(&key.as_str()))
}

fn optional(map: &Map<String, Value>, key: &str, cap: usize) -> Result<Option<String>, ()> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(bounded(text, cap)?)),
        Some(_) => Err(()),
    }
}

fn bounded(text: &str, cap: usize) -> Result<String, ()> {
    super::fits(text, 0, cap).then(|| text.to_owned()).ok_or(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_round_trips_and_an_unknown_item_rejects_it() {
        let value = serde_json::json!({
            "toolbar": [{"type": "button", "id": "refresh", "symbol": "arrow.clockwise", "help": "Refresh"}],
            "rows": [[{"type": "text", "text": "one", "style": "mono"}]],
            "empty": {"title": "None", "symbol": "tray"}
        });
        let panel = parse(&value).unwrap();
        assert_eq!(panel.toolbar.len(), 1);
        assert_eq!(panel.rows.len(), 1);
        assert_eq!(panel.empty.unwrap().title, "None");
        let mut broken = value;
        broken["rows"][0][0]["type"] = "widget".into();
        assert!(parse(&broken).is_err());
        broken["rows"][0][0]["type"] = "text".into();
        broken["extra"] = true.into();
        assert!(parse(&broken).is_err());
    }
}
