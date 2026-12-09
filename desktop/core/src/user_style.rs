//! The person's own style: `style.json`, beside `window.json`, laid over
//! the theme Settings chose. It is the one place a look is customised.
//!
//! Every key is optional; a key that is missing is the theme's. A key at
//! the top level applies to both faces, and one inside `"dark"` or
//! `"light"` to that face only, over the top level's:
//!
//! ```json
//! {
//!   "accent": "#FF8800",
//!   "radius": { "popover": 12, "control": 6, "row": 4 },
//!   "dark": {
//!     "background": "#101418",
//!     "foreground": "#D0D4DA",
//!     "ansi": ["#2A2E36", "#FF5F56", null, null]
//!   },
//!   "light": { "selection": "#FFB000" }
//! }
//! ```
//!
//! - Colours, as `"#RRGGBB"`: `text`, `subtle`, `separator`, `accent`,
//!   `presence`, `warning`, `danger` (the chrome's roles); `background`,
//!   `foreground`, `cursor`, `selection` (the terminal's, and the chrome
//!   sits on its background). `ansi` is up to sixteen colours, normal then
//!   bright; `null` keeps the theme's.
//! - Opacities from 0 to 1: `text_alpha`, `subtle_alpha`,
//!   `separator_alpha`, and `veil` — the white a card lays over glass.
//! - `radius`: corners in points, from 0 to [`MAX_RADIUS`].
//!
//! How see-through Frosted Glass is stays Settings' slider, the one place
//! it is chosen. A system contrast theme still wins over the file.
//!
//! Reading is checked at the boundary. A file that is not JSON is refused
//! whole, with its line and column ([`SyntaxError`]). A key that is not
//! known, a colour that is not one, a value out of range is an [`Issue`]
//! and is left out; the rest of the file still applies.

use std::fmt;
use std::path::PathBuf;

use cordis_ui::{Radii, Style};
use serde_json::{Map, Value};

/// The file's name, in the app's support folder.
pub const FILE_NAME: &str = "style.json";
/// The largest corner the file may ask for, in points.
pub const MAX_RADIUS: f32 = 24.0;

/// Where the file is: beside `window.json`.
pub fn path() -> Option<PathBuf> {
    crate::storage::support_dir().map(|dir| dir.join(FILE_NAME))
}

/// What one face's keys say. `None` keeps the theme's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overrides {
    pub text: Option<u32>,
    pub subtle: Option<u32>,
    pub separator: Option<u32>,
    pub accent: Option<u32>,
    pub presence: Option<u32>,
    pub warning: Option<u32>,
    pub danger: Option<u32>,
    pub text_alpha: Option<f32>,
    pub subtle_alpha: Option<f32>,
    pub separator_alpha: Option<f32>,
    pub background: Option<u32>,
    pub foreground: Option<u32>,
    pub cursor: Option<u32>,
    pub selection: Option<u32>,
    pub ansi: [Option<u32>; 16],
    pub veil: Option<f32>,
    pub popover_radius: Option<f32>,
    pub control_radius: Option<f32>,
    pub row_radius: Option<f32>,
}

impl Overrides {
    /// `style` with these keys over it.
    fn apply(&self, style: Style) -> Style {
        let mut terminal = style.terminal;
        terminal.background = self.background.unwrap_or(terminal.background);
        terminal.foreground = self.foreground.unwrap_or(terminal.foreground);
        terminal.cursor = self.cursor.unwrap_or(terminal.cursor);
        for (slot, chosen) in terminal.ansi.iter_mut().zip(self.ansi) {
            *slot = chosen.unwrap_or(*slot);
        }
        let radius = Radii {
            popover: self.popover_radius.unwrap_or(style.radius.popover),
            control: self.control_radius.unwrap_or(style.radius.control),
            row: self.row_radius.unwrap_or(style.radius.row),
        };
        Style {
            text: self.text.unwrap_or(style.text),
            subtle: self.subtle.unwrap_or(style.subtle),
            separator: self.separator.unwrap_or(style.separator),
            accent: self.accent.unwrap_or(style.accent),
            presence: self.presence.unwrap_or(style.presence),
            warning: self.warning.unwrap_or(style.warning),
            danger: self.danger.unwrap_or(style.danger),
            text_alpha: self.text_alpha.unwrap_or(style.text_alpha),
            subtle_alpha: self.subtle_alpha.unwrap_or(style.subtle_alpha),
            separator_alpha: self.separator_alpha.unwrap_or(style.separator_alpha),
            terminal,
            selection: self.selection.or(style.selection),
            veil: self.veil.unwrap_or(style.veil),
            radius,
            ..style
        }
    }
}

/// The whole file: keys for both faces, then each face's own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UserStyle {
    pub both: Overrides,
    pub dark: Overrides,
    pub light: Overrides,
}

impl UserStyle {
    /// `style` as the file has it: the keys for both faces, then its face's.
    pub fn apply(&self, style: Style) -> Style {
        let face = if style.dark { &self.dark } else { &self.light };
        face.apply(self.both.apply(style))
    }
}

/// A key the file has that was left out, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    /// Where it is: `accent`, `dark.ansi[3]`, `radius.row`.
    pub key: String,
    pub reason: String,
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.key, self.reason)
    }
}

/// A file that is not JSON, or not an object: nothing of it applies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    pub line: usize,
    pub column: usize,
    pub reason: String,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}, column {}: {}", self.line, self.column, self.reason)
    }
}

/// Reads the file's text: what applies, and every key that was left out.
pub fn parse(text: &str) -> Result<(UserStyle, Vec<Issue>), SyntaxError> {
    let value: Value = serde_json::from_str(text).map_err(|error| SyntaxError {
        line: error.line(),
        column: error.column(),
        reason: error.to_string().split(" at line ").next().unwrap_or_default().to_owned(),
    })?;
    let Value::Object(root) = value else {
        return Err(SyntaxError { line: 1, column: 1, reason: "expected an object".into() });
    };
    let mut issues = Vec::new();
    let mut style = UserStyle::default();
    for (key, value) in &root {
        match key.as_str() {
            "dark" | "light" => {
                let Value::Object(face) = value else {
                    issues.push(issue(key, "expected an object"));
                    continue;
                };
                let target = if key == "dark" { &mut style.dark } else { &mut style.light };
                read_face(face, &format!("{key}."), target, &mut issues);
            }
            _ => read_key(key, value, "", &mut style.both, &mut issues),
        }
    }
    Ok((style, issues))
}

fn read_face(
    face: &Map<String, Value>,
    prefix: &str,
    into: &mut Overrides,
    issues: &mut Vec<Issue>,
) {
    for (key, value) in face {
        read_key(key, value, prefix, into, issues);
    }
}

fn read_key(key: &str, value: &Value, prefix: &str, into: &mut Overrides, issues: &mut Vec<Issue>) {
    let at = format!("{prefix}{key}");
    let colour = |slot: &mut Option<u32>, issues: &mut Vec<Issue>| match colour(value) {
        Ok(parsed) => *slot = Some(parsed),
        Err(reason) => issues.push(issue(&at, &reason)),
    };
    let opacity = |slot: &mut Option<f32>, issues: &mut Vec<Issue>| match number(value, 0.0, 1.0) {
        Ok(parsed) => *slot = Some(parsed),
        Err(reason) => issues.push(issue(&at, &reason)),
    };
    match key {
        "text" => colour(&mut into.text, issues),
        "subtle" => colour(&mut into.subtle, issues),
        "separator" => colour(&mut into.separator, issues),
        "accent" => colour(&mut into.accent, issues),
        "presence" => colour(&mut into.presence, issues),
        "warning" => colour(&mut into.warning, issues),
        "danger" => colour(&mut into.danger, issues),
        "background" => colour(&mut into.background, issues),
        "foreground" => colour(&mut into.foreground, issues),
        "cursor" => colour(&mut into.cursor, issues),
        "selection" => colour(&mut into.selection, issues),
        "text_alpha" => opacity(&mut into.text_alpha, issues),
        "subtle_alpha" => opacity(&mut into.subtle_alpha, issues),
        "separator_alpha" => opacity(&mut into.separator_alpha, issues),
        "veil" => opacity(&mut into.veil, issues),
        "ansi" => read_ansi(value, &at, &mut into.ansi, issues),
        "radius" => read_radius(value, &at, into, issues),
        "dark" | "light" => issues.push(issue(&at, "a face inside a face")),
        _ => issues.push(issue(&at, "not a style key")),
    }
}

fn read_ansi(value: &Value, at: &str, into: &mut [Option<u32>; 16], issues: &mut Vec<Issue>) {
    let Value::Array(entries) = value else {
        issues.push(issue(at, "expected a list of up to 16 colours"));
        return;
    };
    if entries.len() > into.len() {
        issues.push(issue(at, "more than 16 colours; the rest are left out"));
    }
    for (index, entry) in entries.iter().take(into.len()).enumerate() {
        if entry.is_null() {
            continue;
        }
        match colour(entry) {
            Ok(parsed) => into[index] = Some(parsed),
            Err(reason) => issues.push(issue(&format!("{at}[{index}]"), &reason)),
        }
    }
}

fn read_radius(value: &Value, at: &str, into: &mut Overrides, issues: &mut Vec<Issue>) {
    let Value::Object(corners) = value else {
        issues.push(issue(at, "expected an object of popover, control and row"));
        return;
    };
    for (key, value) in corners {
        let slot = match key.as_str() {
            "popover" => &mut into.popover_radius,
            "control" => &mut into.control_radius,
            "row" => &mut into.row_radius,
            _ => {
                issues.push(issue(&format!("{at}.{key}"), "not a corner"));
                continue;
            }
        };
        match number(value, 0.0, MAX_RADIUS) {
            Ok(parsed) => *slot = Some(parsed),
            Err(reason) => issues.push(issue(&format!("{at}.{key}"), &reason)),
        }
    }
}

fn issue(key: &str, reason: &str) -> Issue {
    Issue { key: key.to_owned(), reason: reason.to_owned() }
}

/// `"#RRGGBB"`.
fn colour(value: &Value) -> Result<u32, String> {
    let Some(text) = value.as_str() else {
        return Err(format!("expected a colour like \"#RRGGBB\", found {value}"));
    };
    text.strip_prefix('#')
        .filter(|hex| hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()))
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .ok_or_else(|| format!("not a colour like \"#RRGGBB\": {value}"))
}

fn number(value: &Value, min: f32, max: f32) -> Result<f32, String> {
    let parsed = value.as_f64().ok_or_else(|| format!("expected a number, found {value}"))?;
    let parsed = parsed as f32;
    if (min..=max).contains(&parsed) {
        Ok(parsed)
    } else {
        Err(format!("{parsed} is outside {min} to {max}"))
    }
}

/// A file to start from: every key, as the theme draws `light` and `dark`.
pub fn template(light: &Style, dark: &Style) -> String {
    let face = |style: &Style| {
        let hex = |rgb: u32| Value::String(format!("#{rgb:06X}"));
        let terminal = style.terminal;
        let mut face = Map::new();
        for (key, rgb) in [
            ("background", terminal.background),
            ("foreground", terminal.foreground),
            ("cursor", terminal.cursor),
            ("selection", style.selection()),
            ("text", style.text),
            ("subtle", style.subtle),
            ("separator", style.separator),
            ("accent", style.accent),
            ("presence", style.presence),
            ("warning", style.warning),
            ("danger", style.danger),
        ] {
            face.insert(key.into(), hex(rgb));
        }
        for (key, alpha) in [
            ("text_alpha", style.text_alpha),
            ("subtle_alpha", style.subtle_alpha),
            ("separator_alpha", style.separator_alpha),
            ("veil", style.veil),
        ] {
            face.insert(key.into(), rounded(alpha));
        }
        face.insert(
            "ansi".into(),
            Value::Array(terminal.ansi.iter().map(|rgb| hex(*rgb)).collect()),
        );
        Value::Object(face)
    };
    let corners = light.radius;
    let root = serde_json::json!({
        "radius": {
            "popover": rounded(corners.popover),
            "control": rounded(corners.control),
            "row": rounded(corners.row),
        },
        "light": face(light),
        "dark": face(dark),
    });
    let mut text = serde_json::to_string_pretty(&root).unwrap_or_default();
    text.push('\n');
    text
}

/// A float as the file writes it: three places, not `0.550000011920929`.
fn rounded(value: f32) -> Value {
    let value = (f64::from(value) * 1000.0).round() / 1000.0;
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::{self, Theme};

    fn classic(dark: bool) -> Style {
        appearance::style(Theme::Classic, dark, None)
    }

    #[test]
    fn an_override_changes_exactly_its_keys() {
        let (user, issues) = parse(r##"{ "accent": "#FF8800" }"##).unwrap();
        assert!(issues.is_empty());
        for dark in [false, true] {
            let theme = classic(dark);
            let style = user.apply(theme);
            assert_eq!(style.accent, 0xFF8800);
            assert_eq!(Style { accent: theme.accent, ..style }, theme, "nothing else moved");
        }
    }

    #[test]
    fn a_face_section_applies_only_on_its_face_and_over_the_top_level() {
        let text = r##"{
            "background": "#000001",
            "dark": { "background": "#101418", "ansi": ["#010203", null, "#040506"] },
            "light": { "radius": { "row": 9 } }
        }"##;
        let (user, issues) = parse(text).unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        let dark = user.apply(classic(true));
        assert_eq!(dark.terminal.background, 0x101418);
        assert_eq!(dark.ink().surface, 0x101418, "the chrome sits on it");
        assert_eq!(dark.terminal.ansi[0], 0x010203);
        assert_eq!(dark.terminal.ansi[1], classic(true).terminal.ansi[1]);
        assert_eq!(dark.terminal.ansi[2], 0x040506);
        assert_eq!(dark.radius, classic(true).radius);
        let light = user.apply(classic(false));
        assert_eq!(light.terminal.background, 0x000001);
        assert_eq!(light.radius.row, 9.0);
        assert_eq!(light.terminal.ansi, classic(false).terminal.ansi);
    }

    #[test]
    fn bad_keys_are_reported_and_left_out_while_the_rest_applies() {
        let text = r##"{
            "accent": "orange",
            "warning": "#FFAA00",
            "text_alpha": 1.5,
            "colour": "#FFFFFF",
            "radius": { "popover": 99, "row": 2, "edge": 1 },
            "dark": { "ansi": ["#12", "#ABCDEF"], "dark": {} },
            "light": 3
        }"##;
        let (user, issues) = parse(text).unwrap();
        let mut keys: Vec<_> = issues.iter().map(|issue| issue.key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "accent",
                "colour",
                "dark.ansi[0]",
                "dark.dark",
                "light",
                "radius.edge",
                "radius.popover",
                "text_alpha"
            ]
        );
        let style = user.apply(classic(true));
        assert_eq!(style.accent, classic(true).accent);
        assert_eq!(style.warning, 0xFFAA00);
        assert_eq!(style.text_alpha, classic(true).text_alpha);
        assert_eq!(style.radius.row, 2.0);
        assert_eq!(style.radius.popover, classic(true).radius.popover);
        assert_eq!(style.terminal.ansi[1], 0xABCDEF);
        assert!(
            issues.iter().any(|issue| issue.to_string() == "text_alpha: 1.5 is outside 0 to 1")
        );
    }

    #[test]
    fn a_file_that_is_not_json_names_its_line() {
        let error = parse("{\n  \"accent\": \"#FF8800\",\n  oops\n}").unwrap_err();
        assert_eq!(error.line, 3);
        assert!(error.to_string().starts_with("line 3, column "), "{error}");
        assert_eq!(parse("[1]").unwrap_err().reason, "expected an object");
    }

    #[test]
    fn the_template_is_the_theme_and_reads_back_as_it() {
        for theme in Theme::ALL {
            let (light, dark) =
                (appearance::style(theme, false, None), appearance::style(theme, true, None));
            let (user, issues) = parse(&template(&light, &dark)).unwrap();
            assert!(issues.is_empty(), "{issues:?}");
            // Over another theme, the file draws this one.
            let other = appearance::style(Theme::Soft, true, None);
            let drawn = user.apply(other);
            assert_eq!(drawn.terminal, dark.terminal, "{theme:?}");
            assert_eq!(drawn.ink(), dark.ink(), "{theme:?}");
        }
    }
}
