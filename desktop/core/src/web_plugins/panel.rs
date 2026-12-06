//! A `Panel` as the JSON a page sends with `panel.set`.
//!
//! Items are `text`, `symbol`, `dot`, `button`, `header`, `divider`, `busy`
//! and `spacer`. Unknown keys and unknown item types reject the whole panel.
//! The chrome still draws it; this only converts.

use cordis_ui::Tone;
use cordis_ui::panel::{Empty, Item, Panel, TextStyle};
use serde_json::{Map, Value};

const MAX_TOOLBAR: usize = 12;
const MAX_ROWS: usize = 256;
const MAX_ITEMS: usize = 16;
const MAX_TEXT: usize = 1024;
const MAX_ID: usize = 128;
/// The largest `0xRRGGBB` colour.
const MAX_COLOR: u32 = 0xFF_FFFF;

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
        "dot" => dot_item(map),
        "header" if only(map, &["type", "text"]) => {
            Ok(Item::Header(bounded(map.get("text").and_then(Value::as_str).ok_or(())?, MAX_TEXT)?))
        }
        "divider" if only(map, &["type"]) => Ok(Item::Divider),
        "busy" if only(map, &["type"]) => Ok(Item::Busy),
        "spacer" if only(map, &["type"]) => Ok(Item::Spacer),
        "indent" if only(map, &["type"]) => Ok(Item::Indent),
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
        "success" => Tone::Success,
        "warning" => Tone::Warning,
        "danger" => Tone::Danger,
        _ => return Err(()),
    };
    let help = optional(map, "help", MAX_TEXT)?;
    Ok(Item::Symbol { name, tone, help })
}

fn dot_item(map: &Map<String, Value>) -> Result<Item, ()> {
    if !only(map, &["type", "color", "help"]) {
        return Err(());
    }
    let color = map
        .get("color")
        .and_then(Value::as_u64)
        .filter(|color| *color <= u64::from(MAX_COLOR))
        .ok_or(())?;
    let help = optional(map, "help", MAX_TEXT)?;
    Ok(Item::Dot { color: color as u32, help })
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

    #[test]
    fn a_list_has_sections_and_coloured_dots_and_no_colour_past_white() {
        let value = serde_json::json!({
            "rows": [
                [{"type": "header", "text": "Active"}],
                [{"type": "dot", "color": 0x1489FF, "help": "Running"},
                 {"type": "text", "text": "molab", "press": "open:1"}],
                [{"type": "divider"}]
            ]
        });
        let panel = parse(&value).unwrap();
        assert_eq!(panel.rows[0], [Item::Header("Active".into())]);
        assert_eq!(panel.rows[1][0], Item::Dot { color: 0x1489FF, help: Some("Running".into()) });
        assert_eq!(panel.rows[2], [Item::Divider]);
        let mut broken = value;
        broken["rows"][1][0]["color"] = 0x100_0000.into();
        assert!(parse(&broken).is_err());
        broken["rows"][1][0]["color"] = (-1).into();
        assert!(parse(&broken).is_err());
    }
}
