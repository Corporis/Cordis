//! Companion metadata published by the registered Windows protocol handler.

use std::ffi::OsString;
use std::io::Read;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value};
use windows::Win32::UI::Shell::{ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, AssocQueryStringW};
use windows::core::{PCWSTR, PWSTR};

use super::{open_no_follow, open_with_shell, wide};

const LIMIT: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Companion {
    plugin: String,
    executable: Option<String>,
    #[serde(default)]
    settings_fields: Vec<String>,
}

fn handler(raw: &str) -> Option<PathBuf> {
    let url = cordis_desktop_core::web_plugins::settings_url(raw)?;
    let scheme = wide(url.scheme());
    let mut buffer = vec![0; 32768];
    let mut size = buffer.len() as u32;
    // SAFETY: the scheme is NUL terminated and size matches the output buffer.
    unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            ASSOCSTR_EXECUTABLE,
            PCWSTR(scheme.as_ptr()),
            PCWSTR::null(),
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut size,
        )
    }
    .ok()
    .ok()?;
    let end = buffer.iter().position(|&unit| unit == 0)?;
    let path = PathBuf::from(OsString::from_wide(&buffer[..end]));
    (path.is_absolute() && path.is_file()).then_some(path)
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let mut bytes = Vec::new();
    open_no_follow(std::fs::OpenOptions::new().read(true), path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn companion(plugin: &str, raw: &str) -> Option<(PathBuf, Companion)> {
    let handler = std::fs::canonicalize(handler(raw)?).ok()?;
    let declared: Companion = read(&handler.with_extension("cordis.json"))?;
    (declared.plugin == plugin).then_some((handler, declared))
}

pub(crate) fn open_plugin_settings(raw: &str) -> bool {
    handler(raw).is_some() && open_with_shell(raw)
}

pub(crate) fn companion_settings(plugin: &str, raw: &str) -> Option<String> {
    let (handler, declared) = companion(plugin, raw)?;
    let mut values: Map<String, Value> = read(&handler.with_extension("cordis-settings.json"))?;
    values.retain(|key, _| declared.settings_fields.contains(key));
    Some(Value::Object(values).to_string())
}

pub(crate) fn companion_service(plugin: &str, raw: &str) -> Option<PathBuf> {
    let (handler, declared) = companion(plugin, raw)?;
    let executable = declared.executable?;
    let stem = executable.strip_suffix(".exe")?;
    if stem.is_empty() || !stem.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') {
        return None;
    }
    let path = handler.with_file_name(executable);
    open_no_follow(std::fs::OpenOptions::new().read(true), &path).ok()?;
    Some(path)
}
