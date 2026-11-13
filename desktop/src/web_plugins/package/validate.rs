//! Whether a directory is a package this host may install: web files only,
//! bounded in size, and a manifest that parses.

use std::io::Read;
use std::path::Path;

use serde_json::Value;

use crate::web_plugins::manifest::{self, Manifest};

const MAX_ENTRIES: usize = 2000;
pub(crate) const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_TOTAL: u64 = 32 * 1024 * 1024;
const FORBIDDEN: &[&str] =
    &["dylib", "so", "dll", "node", "pyd", "pyc", "pyo", "exe", "bin", "framework"];

pub(super) fn validate(root: &Path) -> Result<Manifest, &'static str> {
    let meta = std::fs::symlink_metadata(root).map_err(|_| "unreadable")?;
    if meta.file_type().is_symlink() {
        return Err("forbidden");
    }
    if !meta.is_dir() {
        return Err("unreadable");
    }
    scan(root)?;
    let text = std::fs::read_to_string(root.join("manifest.json")).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound { "manifest missing" } else { "unreadable" }
    })?;
    let manifest = manifest::parse(&text)?;
    let entry = root.join(&manifest.entrypoint);
    if !entry.starts_with(root) {
        return Err("entrypoint escapes");
    }
    match std::fs::symlink_metadata(&entry) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => Ok(manifest),
        _ => Err("entrypoint missing"),
    }
}

fn scan(root: &Path) -> Result<(), &'static str> {
    let mut pending = vec![root.to_path_buf()];
    let mut seen = 0usize;
    let mut total = 0u64;
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).map_err(|_| "unreadable")? {
            let entry = entry.map_err(|_| "unreadable")?;
            seen += 1;
            if seen > MAX_ENTRIES {
                return Err("too large");
            }
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path).map_err(|_| "unreadable")?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if meta.file_type().is_symlink() || forbidden_extension(&name) {
                return Err("forbidden");
            }
            if is_installer(&name) {
                return Err("install script");
            }
            if meta.is_dir() {
                pending.push(path);
                continue;
            }
            if !meta.is_file() {
                return Err("forbidden");
            }
            if meta.len() > MAX_FILE {
                return Err("too large");
            }
            total += meta.len();
            if total > MAX_TOTAL {
                return Err("too large");
            }
            if is_executable(&meta) || looks_native(&path) {
                return Err("forbidden");
            }
            if name.eq_ignore_ascii_case("package.json") && has_install_hook(&path) {
                return Err("install script");
            }
        }
    }
    Ok(())
}

pub(super) fn copy_into(source: &Path, dest: &Path, depth: usize) -> Result<(), &'static str> {
    if depth > 64 {
        return Err("forbidden");
    }
    for entry in std::fs::read_dir(source).map_err(|_| "unreadable")? {
        let entry = entry.map_err(|_| "unreadable")?;
        let from = entry.path();
        let meta = std::fs::symlink_metadata(&from).map_err(|_| "unreadable")?;
        if meta.file_type().is_symlink() {
            return Err("forbidden");
        }
        let to = dest.join(entry.file_name());
        if meta.is_dir() {
            std::fs::create_dir(&to).map_err(|_| "unreadable")?;
            copy_into(&from, &to, depth + 1)?;
        } else if meta.is_file() {
            std::fs::copy(&from, &to).map_err(|_| "unreadable")?;
        } else {
            return Err("forbidden");
        }
    }
    Ok(())
}

fn forbidden_extension(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| FORBIDDEN.iter().any(|item| ext.eq_ignore_ascii_case(item)))
}

fn is_installer(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "requirements.txt" | "setup.py" | "pipfile" | "pipfile.lock"
    )
}

fn has_install_hook(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else { return false };
    let Ok(value) = serde_json::from_str::<Value>(&text) else { return false };
    let Some(scripts) = value.get("scripts").and_then(Value::as_object) else { return false };
    ["install", "preinstall", "postinstall"].iter().any(|hook| scripts.contains_key(*hook))
}

fn looks_native(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let mut header = [0u8; 4];
    if file.read(&mut header).ok() != Some(4) {
        return false;
    }
    if header[0] == 0x4d && header[1] == 0x5a {
        return true;
    }
    matches!(
        header,
        [0xfe, 0xed, 0xfa, 0xce]
            | [0xce, 0xfa, 0xed, 0xfe]
            | [0xfe, 0xed, 0xfa, 0xcf]
            | [0xcf, 0xfa, 0xed, 0xfe]
            | [0xca, 0xfe, 0xba, 0xbe]
            | [0xbe, 0xba, 0xfe, 0xca]
            | [0x7f, 0x45, 0x4c, 0x46]
    )
}

#[cfg(unix)]
fn is_executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &std::fs::Metadata) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web_plugins::fixtures::{sample_manifest, scratch, write_package};

    #[test]
    fn native_code_symlinks_and_install_scripts_are_refused() {
        let root = scratch();
        let source = root.join("src");
        write_package(&source, &sample_manifest(""), "<p></p>");
        std::fs::write(source.join("libevil.dylib"), b"not a library").unwrap();
        assert_eq!(validate(&source).unwrap_err(), "forbidden");
        std::fs::remove_file(source.join("libevil.dylib")).unwrap();

        std::fs::write(source.join("payload.bin"), [0xfe, 0xed, 0xfa, 0xce]).unwrap();
        assert_eq!(validate(&source).unwrap_err(), "forbidden");
        std::fs::remove_file(source.join("payload.bin")).unwrap();

        std::fs::write(source.join("mod.wasm"), b"\0asm\x01\x00\x00\x00").unwrap();
        assert!(validate(&source).is_ok());

        std::fs::write(source.join("requirements.txt"), b"").unwrap();
        assert_eq!(validate(&source).unwrap_err(), "install script");
        std::fs::remove_file(source.join("requirements.txt")).unwrap();

        std::fs::write(source.join("package.json"), br#"{"scripts":{"postinstall":"echo"}}"#)
            .unwrap();
        assert_eq!(validate(&source).unwrap_err(), "install script");
        std::fs::remove_file(source.join("package.json")).unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("web/index.html", source.join("linked.html")).unwrap();
            assert_eq!(validate(&source).unwrap_err(), "forbidden");
            std::fs::remove_file(source.join("linked.html")).unwrap();
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_manifest_rejects_a_runtime_an_escape_and_a_public_http_url() {
        let root = scratch();
        let source = root.join("src");
        write_package(&source, &sample_manifest("").replace("\"web\"", "\"native\""), "<p></p>");
        assert_eq!(validate(&source).unwrap_err(), "unsupported runtime");
        write_package(&source, &sample_manifest("").replace("\"api\":1", "\"api\":2"), "<p></p>");
        assert_eq!(validate(&source).unwrap_err(), "unsupported api");
        let escaped = sample_manifest("").replace("web/index.html", "../index.html");
        write_package(&source, &escaped, "<p></p>");
        assert_eq!(validate(&source).unwrap_err(), "entrypoint escapes");
        write_package(&source, &sample_manifest(""), "<p></p>");
        std::fs::remove_file(source.join("web/index.html")).unwrap();
        assert_eq!(validate(&source).unwrap_err(), "entrypoint missing");

        write_package(
            &source,
            &sample_manifest(r#", "networkURLs":["https://example.com/jobs"]"#),
            "<p></p>",
        );
        assert_eq!(validate(&source).unwrap_err(), "unknown permission");
        // Nothing in this host hands a page a document, so none may ask to read one.
        let reads = sample_manifest("").replace(r#"["storage.plugin"]"#, r#"["document.read"]"#);
        write_package(&source, &reads, "<p></p>");
        assert_eq!(validate(&source).unwrap_err(), "unknown permission");
        write_package(
            &source,
            &sample_manifest(
                r#", "permissions":["storage.plugin","network"], "networkURLs":["http://example.com/jobs"]"#,
            ),
            "<p></p>",
        );
        assert_eq!(validate(&source).unwrap_err(), "invalid network url");
        write_package(
            &source,
            &sample_manifest(
                r#", "permissions":["storage.plugin","network"], "networkURLs":["http://127.0.0.1:9/jobs"]"#,
            ),
            "<p></p>",
        );
        assert!(validate(&source).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }
}
