//! A web plugin's `manifest.json`. Unknown fields are ignored. The page has
//! not run.

use serde_json::{Map, Value};

/// What a contribution is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Viewer,
    Command,
    Panel,
    StatusBar,
    TabIndicator,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Contribution {
    pub id: String,
    pub kind: Kind,
}

/// The static contract, parsed at install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Manifest {
    pub id: String,
    pub name: String,
    pub symbol: String,
    pub summary: String,
    pub entrypoint: String,
    /// The page reads these when it runs.
    pub storage: bool,
    pub network_urls: Vec<String>,
    /// `network.write`: the page may also POST and PUT to `network_urls`.
    pub network_writes: bool,
    /// An address a custom-scheme app opens, for Open Settings.
    pub settings_url: Option<String>,
    /// `companion`: the page may start the app that opens `settings_url`
    /// and read the settings it publishes. Requires `settings_url`.
    pub companion: bool,
    /// `devices.notify`: the page may send notifications to the person's
    /// other devices (`host.notifyDevices`).
    pub devices: bool,
    #[cfg(any(test, target_os = "macos", windows))]
    pub standalone_status_panel: bool,
    pub contributions: Vec<Contribution>,
}

/// The largest `manifest.json` read.
const MAX_MANIFEST: usize = 256 * 1024;
const MAX_ID: usize = 128;
const MAX_NAME: usize = 128;
const MAX_TEXT: usize = 256;
const MAX_VERSION: usize = 64;
const MAX_RATING: usize = 32;
const MAX_LINK: usize = 2048;
const MAX_SYMBOL: usize = 64;
const MAX_CONTRIBUTIONS: usize = 32;
const MAX_URLS: usize = 16;
const MAX_URL: usize = 2048;

pub(crate) fn parse(text: &str) -> Result<Manifest, &'static str> {
    if text.len() > MAX_MANIFEST {
        return Err("too large");
    }
    let value: Value = serde_json::from_str(text).map_err(|_| "malformed")?;
    let Some(raw) = value.as_object() else { return Err("malformed") };
    supported(raw)?;
    let id = field(raw, "id")?;
    if !valid_id(id) {
        return Err("malformed");
    }
    let name = identity(raw)?;
    if !valid_link(field(raw, "link")?) {
        return Err("invalid link");
    }
    let asked = permissions(raw)?;
    let contributions = contributions(raw)?;
    let network_urls = network_urls(raw, asked.network)?;
    #[cfg(any(test, target_os = "macos", windows))]
    let standalone_status_panel = standalone_status_panel(raw, &contributions);
    let settings_url = settings_url(raw)?;
    if asked.companion && settings_url.is_none() {
        return Err("invalid settings url");
    }
    let summary = optional(raw, "summary")?;
    if !super::fits(summary, 0, MAX_TEXT) {
        return Err("malformed");
    }
    let symbol = symbol(raw)?;
    let entrypoint = field(raw, "entrypoint")?;
    if !valid_entrypoint(entrypoint) {
        return Err("entrypoint escapes");
    }
    Ok(Manifest {
        id: id.to_owned(),
        name: name.to_owned(),
        symbol: symbol.to_owned(),
        summary: summary.to_owned(),
        entrypoint: entrypoint.to_owned(),
        storage: asked.storage,
        network_urls,
        network_writes: asked.network_write,
        settings_url,
        companion: asked.companion,
        devices: asked.devices,
        #[cfg(any(test, target_os = "macos", windows))]
        standalone_status_panel,
        contributions,
    })
}

/// A web page, written for this version of the API.
fn supported(raw: &Map<String, Value>) -> Result<(), &'static str> {
    let runtime = field(raw, "runtime")?;
    if runtime != "web" {
        return Err("unsupported runtime");
    }
    if raw.get("api").and_then(Value::as_i64) != Some(1) {
        return Err("unsupported api");
    }
    Ok(())
}

/// The name, after checking it, the publisher, the version and the age rating.
fn identity(raw: &Map<String, Value>) -> Result<&str, &'static str> {
    let name = field(raw, "name")?;
    if !super::fits(name, 1, MAX_NAME)
        || !super::fits(field(raw, "publisher")?, 1, MAX_NAME)
        || !super::fits(field(raw, "version")?, 1, MAX_VERSION)
        || !super::fits(field(raw, "ageRating")?, 1, MAX_RATING)
    {
        return Err("empty identity");
    }
    Ok(name)
}

/// The permissions a manifest asks for.
#[derive(Default)]
struct Asked {
    storage: bool,
    network: bool,
    network_write: bool,
    companion: bool,
    devices: bool,
}

fn permissions(raw: &Map<String, Value>) -> Result<Asked, &'static str> {
    let permissions = raw.get("permissions").and_then(Value::as_array).ok_or("malformed")?;
    let mut asked = Asked::default();
    for token in permissions {
        let flag = match token.as_str() {
            Some("storage.plugin") => &mut asked.storage,
            Some("network") => &mut asked.network,
            Some("network.write") => &mut asked.network_write,
            Some("companion") => &mut asked.companion,
            Some("devices.notify") => &mut asked.devices,
            Some(_) => return Err("unknown permission"),
            None => return Err("malformed"),
        };
        *flag = true;
    }
    // Writing is to the endpoints `network` declares.
    if asked.network_write && !asked.network {
        return Err("unknown permission");
    }
    Ok(asked)
}

fn contributions(raw: &Map<String, Value>) -> Result<Vec<Contribution>, &'static str> {
    let listed = raw.get("contributions").and_then(Value::as_array).ok_or("malformed")?;
    if listed.len() > MAX_CONTRIBUTIONS {
        return Err("malformed");
    }
    let mut seen = Vec::with_capacity(listed.len());
    let mut contributions = Vec::with_capacity(listed.len());
    for item in listed {
        let contribution = contribution(item)?;
        if seen.contains(&contribution.id) {
            return Err("duplicate contribution");
        }
        seen.push(contribution.id.clone());
        contributions.push(contribution);
    }
    Ok(contributions)
}

fn contribution(item: &Value) -> Result<Contribution, &'static str> {
    let Some(item) = item.as_object() else { return Err("malformed") };
    let kind = match field(item, "kind")? {
        "viewer" => Kind::Viewer,
        "command" => Kind::Command,
        "panel" => Kind::Panel,
        "statusBar" => Kind::StatusBar,
        "tabIndicator" => Kind::TabIndicator,
        _ => return Err("unknown contribution"),
    };
    let id = field(item, "id")?;
    if !valid_contribution_id(id) {
        return Err("empty identity");
    }
    Ok(Contribution { id: id.to_owned(), kind })
}

/// The declared URLs, normalised and without repeats. Any at all needs the
/// `network` permission.
fn network_urls(raw: &Map<String, Value>, network: bool) -> Result<Vec<String>, &'static str> {
    let urls = match raw.get("networkURLs") {
        None => &[][..],
        Some(Value::Array(urls)) => urls.as_slice(),
        Some(_) => return Err("malformed"),
    };
    if urls.len() > MAX_URLS {
        return Err("malformed");
    }
    let mut network_urls = Vec::with_capacity(urls.len());
    for url in urls {
        let Some(url) = url.as_str() else { return Err("invalid network url") };
        let url = network_url(url).ok_or("invalid network url")?.to_string();
        if !network_urls.contains(&url) {
            network_urls.push(url);
        }
    }
    if !urls.is_empty() && !network {
        return Err("unknown permission");
    }
    Ok(network_urls)
}

#[cfg(any(test, target_os = "macos", windows))]
fn standalone_status_panel(raw: &Map<String, Value>, contributions: &[Contribution]) -> bool {
    raw.get("standaloneStatusPanel").and_then(Value::as_bool).unwrap_or(false)
        && [Kind::StatusBar, Kind::Panel]
            .iter()
            .all(|kind| contributions.iter().any(|item| item.kind == *kind))
}

fn settings_url(raw: &Map<String, Value>) -> Result<Option<String>, &'static str> {
    match raw.get("settingsURL") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(url)) => {
            custom_url(url).map(|url| Some(url.to_string())).ok_or("invalid settings url")
        }
        Some(_) => Err("invalid settings url"),
    }
}

/// Schemes the system, the network or this app answer: a settings address
/// opens a package's own app, never one of these.
const SYSTEM_SCHEMES: &[&str] = &[
    "about",
    "afp",
    "applescript",
    "blob",
    "cifs",
    "data",
    "facetime",
    "facetime-audio",
    "file",
    "ftp",
    "ftps",
    "help",
    "http",
    "https",
    "itms",
    "itms-apps",
    "javascript",
    "macappstore",
    "mailto",
    "message",
    "news",
    "nfs",
    "plugin",
    "rdp",
    "sftp",
    "sms",
    "smb",
    "ssh",
    "tel",
    "telnet",
    "cordis",
    "vnc",
    "ws",
    "wss",
];

/// An address with a custom scheme and an authority: `scheme://…`, no
/// userinfo, nothing a system scheme or a URL parser would take otherwise.
pub fn custom_url(text: &str) -> Option<url::Url> {
    if text.len() > MAX_URL || text.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let url = url::Url::parse(text).ok()?;
    let scheme = url.scheme();
    let windows_scheme = cfg!(windows)
        && (matches!(scheme, "search" | "search-ms" | "windows")
            || scheme.starts_with("ms-")
            || scheme.starts_with("x-ms-"));
    let custom =
        !SYSTEM_SCHEMES.contains(&scheme) && !scheme.starts_with("x-apple") && !windows_scheme;
    let plain = url.username().is_empty() && url.password().is_none();
    (custom && plain && url.host_str().is_some_and(|host| !host.is_empty())).then_some(url)
}

/// `symbol`, else a puzzle piece.
fn symbol(raw: &Map<String, Value>) -> Result<&str, &'static str> {
    let symbol = match optional(raw, "symbol")? {
        "" => "puzzlepiece.extension",
        symbol => symbol,
    };
    if !super::fits(symbol, 1, MAX_SYMBOL) {
        return Err("malformed");
    }
    Ok(symbol)
}

fn field<'a>(raw: &'a Map<String, Value>, key: &str) -> Result<&'a str, &'static str> {
    raw.get(key).and_then(Value::as_str).ok_or("malformed")
}

fn optional<'a>(raw: &'a Map<String, Value>, key: &str) -> Result<&'a str, &'static str> {
    match raw.get(key) {
        None | Some(Value::Null) => Ok(""),
        Some(Value::String(text)) => Ok(text),
        Some(_) => Err("malformed"),
    }
}

/// Reverse-DNS: letters, digits, `.`, `_`, `-`, with a dot, and no `..`.
pub(crate) fn valid_id(id: &str) -> bool {
    (1..=MAX_ID).contains(&id.len())
        && id.contains('.')
        && !id.contains("..")
        && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn valid_contribution_id(id: &str) -> bool {
    (1..=MAX_ID).contains(&id.len())
        && !id.contains("..")
        && !id.starts_with('/')
        && !id.ends_with('/')
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'/'))
}

/// A relative path of `.html` or `.htm` that cannot leave the package.
fn valid_entrypoint(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.starts_with('\\') || path.contains('\\') {
        return false;
    }
    let mut parts = 0;
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return false;
        }
        parts += 1;
    }
    if parts == 0 {
        return false;
    }
    let ext = path.rsplit('.').next().unwrap_or("");
    matches!(ext, "html" | "htm")
}

fn valid_link(text: &str) -> bool {
    if text.len() > MAX_LINK {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    host_of(&lower).is_some() && (lower.starts_with("https://") || lower.starts_with("http://"))
}

/// `http` only for loopback. Anything else is `https`, with no userinfo.
pub(crate) fn network_url(text: &str) -> Option<url::Url> {
    if text.len() > MAX_URL || text.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let url = url::Url::parse(text).ok()?;
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return None;
    }
    match (url.scheme(), url.host_str()) {
        ("https", Some(_)) | ("http", Some("localhost" | "127.0.0.1" | "[::1]")) => Some(url),
        _ => None,
    }
}

fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = if let Some(rest) = authority.strip_prefix('[') {
        let (host, _) = rest.split_once(']')?;
        host
    } else {
        authority.split(':').next()?
    };
    (!host.is_empty()).then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_plugins::fixtures::sample_manifest;

    fn with(permissions: &str, extra: &str) -> Result<Manifest, &'static str> {
        let text = sample_manifest(extra)
            .replace(r#"["storage.plugin"]"#, &format!("[\"storage.plugin\"{permissions}]"));
        parse(&text)
    }

    #[test]
    fn notifying_other_devices_is_a_permission_a_manifest_declares() {
        assert!(with(r#","devices.notify""#, "").unwrap().devices);
        assert!(!with("", "").unwrap().devices);
    }

    #[test]
    fn writes_and_a_companion_are_permissions_a_manifest_declares() {
        let reads = with(r#","network""#, r#", "networkURLs":["https://example.com/a"]"#).unwrap();
        assert!(!reads.network_writes && !reads.companion);
        let urls = r#", "networkURLs":["https://example.com/a"]"#;
        assert!(with(r#","network","network.write""#, urls).unwrap().network_writes);
        assert_eq!(with(r#","network.write""#, "").unwrap_err(), "unknown permission");

        let settings = r#", "settingsURL":"example-app://settings""#;
        let companion = with(r#","companion""#, settings).unwrap();
        assert!(companion.companion);
        assert_eq!(companion.settings_url.as_deref(), Some("example-app://settings"));
        assert!(!with("", settings).unwrap().companion, "a settings address alone starts nothing");
        assert_eq!(with(r#","companion""#, "").unwrap_err(), "invalid settings url");
    }

    #[test]
    fn a_settings_address_is_any_custom_scheme_and_no_system_one() {
        let url =
            |url: &str| with("", &format!(r#", "settingsURL":"{url}""#)).map(|m| m.settings_url);
        assert_eq!(
            url("Example.App://settings/").unwrap().as_deref(),
            Some("example.app://settings/")
        );
        for refused in [
            "https://example.com/settings",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "x-apple.systempreferences:com.apple.preference.security",
            "smb://server/share",
            "cordis://settings",
            "example://user@settings",
            "example://set tings",
            "settings",
        ] {
            assert_eq!(url(refused).unwrap_err(), "invalid settings url", "{refused}");
        }
        assert_eq!(
            url(&format!("example://{}", "a".repeat(MAX_URL))).unwrap_err(),
            "invalid settings url"
        );
    }

    #[test]
    fn the_symbol_is_the_manifests_own_and_an_old_glyph_is_ignored() {
        let glyph = parse(&sample_manifest(r#", "glyph":"hammer""#)).unwrap();
        assert_eq!(glyph.symbol, "puzzlepiece.extension");
        let symbol = parse(&sample_manifest(r#", "symbol":"hammer""#)).unwrap();
        assert_eq!(symbol.symbol, "hammer");
    }
}
