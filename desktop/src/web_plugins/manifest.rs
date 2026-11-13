//! A web plugin's `manifest.json`. Unknown fields are ignored, so a package
//! written for the Apple host still parses. The page has not run.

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
    #[cfg(any(test, feature = "web"))]
    pub storage: bool,
    pub network_urls: Vec<String>,
    pub settings_url: Option<String>,
    #[cfg(any(test, all(feature = "gui", feature = "web", target_os = "macos")))]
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
    let (storage, network) = permissions(raw)?;
    let contributions = contributions(raw)?;
    let network_urls = network_urls(raw, network)?;
    #[cfg(any(test, all(feature = "gui", feature = "web", target_os = "macos")))]
    let standalone_status_panel = standalone_status_panel(raw, &contributions);
    let settings_url = settings_url(raw)?;
    let summary = optional(raw, "summary")?;
    if !super::fits(summary, 0, MAX_TEXT) {
        return Err("malformed");
    }
    let symbol = symbol(raw)?;
    let entrypoint = field(raw, "entrypoint")?;
    if !valid_entrypoint(entrypoint) {
        return Err("entrypoint escapes");
    }
    // The page is the only reader. This build still rejects a bad permission.
    #[cfg(not(any(test, feature = "web")))]
    let _ = storage;
    Ok(Manifest {
        id: id.to_owned(),
        name: name.to_owned(),
        symbol: symbol.to_owned(),
        summary: summary.to_owned(),
        entrypoint: entrypoint.to_owned(),
        #[cfg(any(test, feature = "web"))]
        storage,
        network_urls,
        settings_url,
        #[cfg(any(test, all(feature = "gui", feature = "web", target_os = "macos")))]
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

/// Whether the manifest asks for `(storage.plugin, network)`.
fn permissions(raw: &Map<String, Value>) -> Result<(bool, bool), &'static str> {
    let permissions = raw.get("permissions").and_then(Value::as_array).ok_or("malformed")?;
    let mut storage = false;
    let mut network = false;
    for token in permissions {
        match token.as_str() {
            Some("storage.plugin") => storage = true,
            Some("network") => network = true,
            Some(_) => return Err("unknown permission"),
            None => return Err("malformed"),
        }
    }
    Ok((storage, network))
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

#[cfg(any(test, all(feature = "gui", feature = "web", target_os = "macos")))]
fn standalone_status_panel(raw: &Map<String, Value>, contributions: &[Contribution]) -> bool {
    raw.get("standaloneStatusPanel").and_then(Value::as_bool).unwrap_or(false)
        && [Kind::StatusBar, Kind::Panel]
            .iter()
            .all(|kind| contributions.iter().any(|item| item.kind == *kind))
}

fn settings_url(raw: &Map<String, Value>) -> Result<Option<String>, &'static str> {
    match raw.get("settingsURL") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(url))
            if url.eq_ignore_ascii_case("nerve://settings")
                || url.eq_ignore_ascii_case("nerve://settings/") =>
        {
            Ok(Some("nerve://settings".to_owned()))
        }
        Some(_) => Err("invalid settings url"),
    }
}

/// `symbol`, else the Apple host's `glyph`, else a puzzle piece.
fn symbol(raw: &Map<String, Value>) -> Result<&str, &'static str> {
    let symbol = match (optional(raw, "symbol")?, optional(raw, "glyph")?) {
        (symbol, _) if !symbol.is_empty() => symbol,
        (_, glyph) if !glyph.is_empty() => glyph,
        _ => "puzzlepiece.extension",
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
