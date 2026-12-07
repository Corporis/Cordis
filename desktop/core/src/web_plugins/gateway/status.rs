//! What a page shows outside its own view: the status meter, the marks on
//! terminal tabs, and its panel.

use std::ops::RangeInclusive;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

use cordis_plugin::{Status, TabIndicator};
use serde_json::{Map, Value, json};

use super::validate::{err, json_value, object, ok, terminal_target};
use super::{Bridge, MAX_TITLE, Marks};
use crate::sync::lock;
use crate::web_plugins::{fits, panel};

const MAX_INDICATORS: usize = 512;
/// At most this many segments in one meter.
const MAX_SEGMENTS: usize = 32;
/// A longer label is cut to this many characters.
const MAX_LABEL: usize = 256;
/// The largest `0xRRGGBB` color.
const MAX_COLOR: u32 = 0xFF_FFFF;
/// The ribbon's width and thickness, in logical points.
const RIBBON_WIDTH: RangeInclusive<f64> = 12.0..=120.0;
const RIBBON_THICKNESS: RangeInclusive<f64> = 3.0..=12.0;
/// The tallest panel a page may ask for, in logical points.
const PANEL_HEIGHT: RangeInclusive<u64> = 1..=720;

/// How a segment pulses: `(period in seconds, amplitude)`.
type Pulse = (f32, f32);
const BREATHE_BUSY: Pulse = (2.2, 0.14);
const MONITOR: Pulse = (2.8, 0.10);
const PULSE_BUSY: Pulse = (2.2, 0.12);
const PULSE_ATTENTION: Pulse = (1.4, 0.16);
const PULSE_PROBLEM: Pulse = (0.9, 0.16);
const STILL: Pulse = (0.0, 0.0);

impl Bridge {
    pub(super) fn set_status(&self, payload: &str) -> String {
        let Some((name, status)) = &self.web.status else { return err("permissionDenied") };
        let Ok(map) = object(payload) else { return err("malformed") };
        let Some(raw) =
            map.get("segments").and_then(Value::as_array).filter(|raw| raw.len() <= MAX_SEGMENTS)
        else {
            return err("malformed");
        };
        let Some(parsed) = segments(raw) else { return err("malformed") };
        let ribbon = map.get("ribbon");
        let motion = ribbon.and_then(|ribbon| ribbon["motion"].as_str());
        let Ok(ribbon_size) = ribbon_size(ribbon) else { return err("malformed") };
        let ribbon_pulses = pulses(raw, &parsed, motion);
        let next = Some(Status {
            label: label(&map, name),
            segments: scaled(parsed),
            ribbon_size,
            ribbon_sweep: sweeps(ribbon, motion),
            ribbon_transition: matches!(
                motion,
                Some("transitionsOnly" | "breathe" | "shimmer" | "statusPulse" | "full")
            ),
            ribbon_idle_color: idle_color(ribbon),
            ribbon_pulses,
            hidden: map.get("hidden").and_then(Value::as_bool).unwrap_or(false),
        });
        self.publish_status(status, next);
        ok(Value::Null)
    }

    fn publish_status(&self, status: &Mutex<Option<Status>>, next: Option<Status>) {
        let mut current = lock(status);
        if *current != next {
            *current = next;
            drop(current);
            self.host.refresh();
        }
    }

    pub(super) fn set_indicators(&self, payload: &str) -> String {
        let Some((id, indicators)) = &self.web.indicators else {
            return err("permissionDenied");
        };
        let Ok(items) = serde_json::from_str::<Vec<Value>>(payload) else {
            return err("malformed");
        };
        if items.len() > MAX_INDICATORS {
            return err("malformed");
        }
        let mut marks = Marks::with_capacity(items.len());
        for item in items {
            let Some(target) = terminal_target(&item["target"]) else { return err("malformed") };
            let Some(color) = item["color"].as_u64().filter(|color| *color <= u64::from(MAX_COLOR))
            else {
                return err("malformed");
            };
            let Some(label) = item["label"].as_str().filter(|label| fits(label, 1, MAX_TITLE))
            else {
                return err("malformed");
            };
            if marks
                .insert(target, TabIndicator { color: color as u32, label: label.into() })
                .is_some()
            {
                return err("malformed");
            }
        }
        if marks.is_empty() {
            self.clear_indicators();
        } else {
            let mut current = lock(indicators);
            if current.get(id) != Some(&marks) {
                current.insert(*id, marks);
                drop(current);
                self.host.refresh();
            }
        }
        ok(Value::Null)
    }

    pub(super) fn clear_indicators(&self) {
        if let Some((id, indicators)) = &self.web.indicators {
            let removed = lock(indicators).remove(id);
            if removed.is_some() {
                self.host.refresh();
            }
        }
    }

    pub(super) fn set_panel(&self, payload: &str) -> String {
        let Ok(value) = json_value(payload) else { return err("malformed") };
        match panel::parse(&value) {
            Ok(panel) => {
                self.replace(panel);
                ok(json!({}))
            }
            Err(()) => err("malformed"),
        }
    }

    pub(super) fn set_panel_height(&self, payload: &str) -> String {
        if !self.web.has_panel {
            return err("permissionDenied");
        }
        let Ok(map) = object(payload) else { return err("malformed") };
        let Some(height) = map
            .get("height")
            .and_then(Value::as_u64)
            .filter(|height| PANEL_HEIGHT.contains(height))
        else {
            return err("malformed");
        };
        if self.web.panel_height.swap(height as u32, Ordering::Relaxed) != height as u32 {
            self.host.refresh();
        }
        ok(Value::Null)
    }

    /// Closes the plugin's panel: its own view, or the list over its meter.
    pub(super) fn dismiss_panel(&self) -> String {
        if !self.web.has_panel && self.web.status.is_none() {
            return err("permissionDenied");
        }
        self.host.dismiss_panel();
        ok(Value::Null)
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn retry_panel(&self) -> String {
        let Some((shared, true)) = &self.status_panel else {
            return err("permissionDenied");
        };
        let background = lock(shared).background.upgrade();
        let Some(background) = background else { return err("unavailable") };
        background.note(json!({"type":"retryPanel"}));
        ok(Value::Null)
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn panel_state(&self, payload: &str) -> String {
        let Some((shared, visible)) = &self.status_panel else { return err("permissionDenied") };
        let mut state = lock(shared);
        if *visible {
            state.subscribed = true;
            return ok(state.snapshot.clone().unwrap_or(Value::Null));
        }
        let Ok(value) = json_value(payload) else { return err("malformed") };
        state.snapshot = Some(value);
        let panel = state.subscribed.then(|| state.panel.upgrade()).flatten();
        drop(state);
        if let Some(panel) = panel {
            // Each publication replaces the full state. Coalesce snapshots while
            // the view is drawing without discarding command or activation events.
            let mut events = lock(&panel.events);
            events.retain(|event| !event.starts_with(r#"{"type":"panelState"}"#));
            events.push(r#"{"type":"panelState"}"#.to_owned());
            drop(events);
            panel.host.refresh();
        }
        ok(Value::Null)
    }
}

/// Each segment's color and weight; `None` when one is not a whole color
/// and a finite weight of at least zero.
fn segments(raw: &[Value]) -> Option<Vec<(u32, f64)>> {
    raw.iter()
        .map(|segment| {
            let color = segment["color"].as_f64()?;
            let weight = segment["weight"].as_f64()?;
            ((0.0..=f64::from(MAX_COLOR)).contains(&color)
                && color.fract() == 0.0
                && weight.is_finite()
                && weight >= 0.0)
                .then_some((color as u32, weight))
        })
        .collect()
}

/// The page's label, or its name, without control characters.
fn label(map: &Map<String, Value>, name: &str) -> String {
    map.get("label")
        .and_then(Value::as_str)
        .unwrap_or(name)
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_LABEL)
        .collect()
}

/// One pulse for each segment that has weight.
fn pulses(raw: &[Value], parsed: &[(u32, f64)], motion: Option<&str>) -> Vec<Pulse> {
    raw.iter()
        .zip(parsed)
        .filter(|(_, (_, weight))| *weight > 0.0)
        .map(|(segment, _)| pulse(motion, segment["status"].as_str()))
        .collect()
}

fn pulse(motion: Option<&str>, status: Option<&str>) -> Pulse {
    let status_pulse = matches!(motion, Some("statusPulse" | "full"));
    match (motion, status) {
        (Some("breathe"), Some("running" | "waiting")) => BREATHE_BUSY,
        (Some("breathe" | "statusPulse" | "full"), Some("monitor")) => MONITOR,
        (_, Some("running" | "waiting")) if status_pulse => PULSE_BUSY,
        (_, Some("attention")) if status_pulse => PULSE_ATTENTION,
        (_, Some("problem")) if status_pulse => PULSE_PROBLEM,
        _ => STILL,
    }
}

/// The segments with weight, each relative to the heaviest.
fn scaled(parsed: Vec<(u32, f64)>) -> Vec<(u32, f32)> {
    let max = parsed.iter().map(|(_, weight)| *weight).fold(0.0, f64::max);
    parsed
        .into_iter()
        .filter(|(_, weight)| *weight > 0.0)
        .map(|(color, weight)| (color, (weight / max) as f32))
        .collect()
}

/// `Err` when a ribbon is there and its width or thickness is out of range.
fn ribbon_size(ribbon: Option<&Value>) -> Result<Option<(f32, f32)>, ()> {
    let Some(ribbon) = ribbon else { return Ok(None) };
    let width = ribbon["width"].as_f64().filter(|value| RIBBON_WIDTH.contains(value)).ok_or(())?;
    let thickness =
        ribbon["thickness"].as_f64().filter(|value| RIBBON_THICKNESS.contains(value)).ok_or(())?;
    Ok(Some((width as f32, thickness as f32)))
}

fn sweeps(ribbon: Option<&Value>, motion: Option<&str>) -> bool {
    matches!(motion, Some("shimmer" | "full"))
        || (motion.is_none()
            && ribbon.and_then(|ribbon| ribbon["sweep"].as_bool()).unwrap_or(false))
}

fn idle_color(ribbon: Option<&Value>) -> Option<u32> {
    ribbon
        .and_then(|ribbon| ribbon["idleColor"].as_u64())
        .filter(|color| *color <= u64::from(MAX_COLOR))
        .map(|color| color as u32)
}
