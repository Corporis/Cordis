//! Install Latest Release: a package from a GitHub repository's newest
//! release (`GitHubLatestRelease`), installed as a folder is — the same
//! checks, the same refusal of native code.
//!
//! The archive comes over HTTPS only, from GitHub's own hosts, through the
//! system curl with nothing of the person's (no config, cookies, proxy or
//! netrc) and no redirect followed blindly: the one GitHub gives for an
//! archive is read, checked, then fetched. It is held to [`zip::LIMIT`].

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use crate::web_plugins::Package;

use super::zip;

const NOT_A_REPOSITORY: &str = "not a GitHub repository";
const NO_RELEASE: &str = "no release";
const UNAVAILABLE: &str = "unavailable";
const API: &str = "https://api.github.com";
const HOSTS: [&str; 3] = ["api.github.com", "codeload.github.com", "github.com"];
const RELEASE_LIMIT: usize = 1024 * 1024;

/// `github.com/owner/repo`, with or without a scheme, `www.` or `.git`;
/// a query or fragment is ignored (`GitHubRepository.parse`).
pub(super) fn repository(text: &str) -> Option<(String, String)> {
    let mut raw = text.trim();
    raw = raw.strip_prefix("https://").or_else(|| raw.strip_prefix("http://")).unwrap_or(raw);
    if raw.len() >= 4 && raw[..4].eq_ignore_ascii_case("www.") {
        raw = &raw[4..];
    }
    if raw.len() < 11 || !raw[..11].eq_ignore_ascii_case("github.com/") {
        return None;
    }
    let mut rest = &raw[11..];
    if let Some(cut) = rest.find(['?', '#']) {
        rest = &rest[..cut];
    }
    let rest = rest.trim_end_matches('/');
    let rest = match rest.len().checked_sub(4) {
        Some(at) if rest[at..].eq_ignore_ascii_case(".git") => &rest[..at],
        _ => rest,
    };
    let (owner, name) = rest.split_once('/')?;
    (owner_valid(owner) && name_valid(name)).then(|| (owner.to_owned(), name.to_owned()))
}

fn owner_valid(owner: &str) -> bool {
    (1..=39).contains(&owner.len())
        && !owner.starts_with('-')
        && !owner.ends_with('-')
        && owner.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn name_valid(name: &str) -> bool {
    (1..=100).contains(&name.len())
        && name != "."
        && name != ".."
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// A release's tag as a path segment can carry it (`GitHubTag.check`).
pub(super) fn tag_valid(tag: &str) -> bool {
    (1..=128).contains(&tag.len())
        && tag != "."
        && !tag.contains("..")
        && tag.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
}

/// Only HTTPS, only GitHub, no credentials in the address. The address is
/// handed to curl as written, so nothing the URL parser would quietly drop
/// — a space, a tab, a line break — may be in it.
pub(super) fn allowed(address: &str) -> bool {
    if address.contains(|c: char| c.is_whitespace() || c.is_control()) {
        return false;
    }
    url::Url::parse(address).is_ok_and(|url| {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.host_str().is_some_and(|host| HOSTS.contains(&host.to_lowercase().as_str()))
    })
}

/// One GET: the status, where it redirects, and the body, written to `into`.
fn get(
    address: &str,
    accept: &str,
    limit: usize,
    into: &Path,
) -> Result<(u16, String), &'static str> {
    if !allowed(address) {
        return Err(UNAVAILABLE);
    }
    let output = Command::new("/usr/bin/curl")
        .env_clear()
        .args(["--disable", "--silent", "--no-location", "--globoff", "--noproxy", "*"])
        .args(["--proto", "=https", "--connect-timeout", "10", "--max-time", "120"])
        .args(["--max-filesize", &limit.to_string()])
        .args([
            "--header",
            &format!("Accept: {accept}"),
            "--header",
            "X-GitHub-Api-Version: 2022-11-28",
        ])
        .args(["--user-agent", "Cordis", "--write-out", "%{http_code} %{redirect_url}"])
        .arg("--output")
        .arg(into)
        .arg("--url")
        .arg(address)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| UNAVAILABLE)?;
    if !output.status.success() {
        return Err(UNAVAILABLE);
    }
    written(&output.stdout)
}

/// curl's `--write-out`: the status, and the address the answer redirects
/// to, which is the far side's.
pub(super) fn written(stdout: &[u8]) -> Result<(u16, String), &'static str> {
    let written = std::str::from_utf8(stdout).map_err(|_| UNAVAILABLE)?;
    let (status, redirect) = written.split_once(' ').unwrap_or((written, ""));
    let status = status.trim().parse().map_err(|_| UNAVAILABLE)?;
    Ok((status, redirect.trim().to_owned()))
}

/// A redirect that is followed: a redirecting status to a GitHub HTTPS address.
pub(super) fn follows(status: u16, next: &str) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308) && allowed(next)
}

/// The newest release's tag.
fn latest_tag(owner: &str, name: &str, staging: &Path) -> Result<String, &'static str> {
    let file = staging.join("release.json");
    let address = format!("{API}/repos/{owner}/{name}/releases/latest");
    match get(&address, "application/vnd.github+json", RELEASE_LIMIT, &file)? {
        (404, _) => return Err(NO_RELEASE),
        (200, _) => {}
        _ => return Err(UNAVAILABLE),
    }
    release_tag(&std::fs::read(&file).map_err(|_| UNAVAILABLE)?)
}

/// The tag the API's answer names, when a path segment can carry it.
pub fn release_tag(json: &[u8]) -> Result<String, &'static str> {
    let release: serde_json::Value = serde_json::from_slice(json).map_err(|_| UNAVAILABLE)?;
    release["tag_name"].as_str().filter(|tag| tag_valid(tag)).map(str::to_owned).ok_or(UNAVAILABLE)
}

/// The release's source archive: the API names where it is, and that
/// address is checked before it is fetched.
fn archive(owner: &str, name: &str, tag: &str, staging: &Path) -> Result<Vec<u8>, &'static str> {
    let file = staging.join("release.zip");
    let mut address = format!("{API}/repos/{owner}/{name}/zipball/{tag}");
    for _ in 0..3 {
        match get(&address, "application/octet-stream", zip::LIMIT, &file)? {
            (200, _) => {
                let bytes = std::fs::read(&file).map_err(|_| UNAVAILABLE)?;
                return if bytes.is_empty() { Err(UNAVAILABLE) } else { Ok(bytes) };
            }
            (status, next) if follows(status, &next) => address = next,
            _ => return Err(UNAVAILABLE),
        }
    }
    Err(UNAVAILABLE)
}

/// The package in an extracted archive: at its top, or in its one folder.
pub(super) fn package_root(extracted: &Path) -> Result<PathBuf, &'static str> {
    if extracted.join("manifest.json").is_file() {
        return Ok(extracted.to_path_buf());
    }
    let rooted: Vec<PathBuf> = std::fs::read_dir(extracted)
        .map_err(|_| "unreadable")?
        .filter_map(Result::ok)
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() && path.join("manifest.json").is_file())
        .collect();
    match rooted.as_slice() {
        [root] => Ok(root.clone()),
        _ => Err("manifest missing"),
    }
}

/// A private folder of this account's own, gone when dropped.
struct Staging(PathBuf);

impl Staging {
    fn new() -> Result<Self, &'static str> {
        let path = std::env::temp_dir().join(format!("CordisPlugin-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).map_err(|_| "unreadable")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                .map_err(|_| "unreadable")?;
        }
        Ok(Self(path))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Installs the newest release of the repository `address` names into
/// `plugins_root`. Off the window's thread: it waits on the network.
pub fn install_latest_release(
    address: &str,
    plugins_root: &Path,
) -> Result<Arc<dyn Package>, &'static str> {
    let (owner, name) = repository(address).ok_or(NOT_A_REPOSITORY)?;
    let staging = Staging::new()?;
    let tag = latest_tag(&owner, &name, &staging.0)?;
    let bytes = archive(&owner, &name, &tag, &staging.0)?;
    let extracted = staging.0.join("package");
    std::fs::create_dir(&extracted).map_err(|_| "unreadable")?;
    zip::extract(&bytes, &extracted)?;
    super::install(&package_root(&extracted)?, plugins_root)
}

#[cfg(test)]
mod tests {
    use super::super::{sample_manifest, scratch};
    use super::*;

    #[test]
    fn a_repository_is_named_as_github_shows_it() {
        let wanted = Some(("owner".to_owned(), "repo.js".to_owned()));
        for typed in [
            "github.com/owner/repo.js",
            " https://github.com/owner/repo.js/ ",
            "http://www.GitHub.com/owner/repo.js.git",
            "https://github.com/owner/repo.js?tab=readme#top",
        ] {
            assert_eq!(repository(typed), wanted, "{typed}");
        }
        for bad in [
            "",
            "owner/repo",
            "https://gitlab.com/owner/repo",
            "github.com/owner",
            "github.com/owner/repo/tree/main",
            "github.com/-owner/repo",
            "github.com/owner/..",
            "github.com/own er/repo",
        ] {
            assert_eq!(repository(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_a_plain_tag_and_a_github_https_address_are_used() {
        assert!(tag_valid("v1.2.0-beta_1"));
        for bad in ["", "..", "v1/../x", "v 1", "v1?x", &"v".repeat(129)] {
            assert!(!tag_valid(bad), "{bad}");
        }
        assert!(allowed("https://codeload.github.com/o/r/legacy.zip/refs/tags/v1"));
        for bad in [
            "https://git\thub.com/o/r",
            "https://github.com/o/r\n",
            "http://codeload.github.com/o/r",
            "https://user:pw@github.com/o/r",
            "https://evil.example/o/r",
            "https://github.com.evil.example/o/r",
            "file:///etc/passwd",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
    }

    #[test]
    fn the_release_answer_and_curls_report_are_read_strictly() {
        assert_eq!(release_tag(br#"{"tag_name":"v1.0"}"#), Ok("v1.0".to_owned()));
        for bad in [&br#"{"tag_name":"../x"}"#[..], br#"{"name":"v1"}"#, b"[", b""] {
            assert_eq!(release_tag(bad), Err(UNAVAILABLE));
        }
        let next = "https://codeload.github.com/o/r/legacy.zip/refs/tags/v1";
        assert_eq!(written(format!("302 {next}\n").as_bytes()), Ok((302, next.to_owned())));
        assert_eq!(written(b"200 "), Ok((200, String::new())));
        assert_eq!(written(b"x y"), Err(UNAVAILABLE));
        assert!(follows(302, next));
        assert!(!follows(200, next));
        assert!(!follows(302, "https://evil.example/x"));
    }

    #[test]
    fn an_extracted_release_installs_as_a_folder_does() {
        let root = scratch();
        let plugins = root.join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        let manifest = sample_manifest("");
        let archive = zip::tests::zip(
            &[
                ("owner-repo-abc/manifest.json", manifest.as_bytes(), 0o100_644),
                ("owner-repo-abc/web/index.html", b"<p>jobs</p>", 0o100_644),
            ],
            true,
        );
        let extracted = root.join("extracted");
        std::fs::create_dir_all(&extracted).unwrap();
        zip::extract(&archive, &extracted).unwrap();
        let package = package_root(&extracted).unwrap();
        assert!(package.ends_with("owner-repo-abc"));
        let plugin = super::super::install(&package, &plugins).unwrap();
        assert_eq!(plugin.metadata().id, "dev.example.jobs");
        assert_eq!(package_root(&package.join("web")).err(), Some("manifest missing"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_release_carrying_native_code_is_refused_like_a_folder() {
        let root = scratch();
        let manifest = sample_manifest("");
        let archive = zip::tests::zip(
            &[
                ("r/manifest.json", manifest.as_bytes(), 0o100_644),
                ("r/web/index.html", b"<p>jobs</p>", 0o100_644),
                ("r/web/helper.dylib", b"\xCF\xFA\xED\xFE", 0o100_644),
            ],
            false,
        );
        let extracted = root.join("extracted");
        std::fs::create_dir_all(&extracted).unwrap();
        zip::extract(&archive, &extracted).unwrap();
        let installed = super::super::install(&package_root(&extracted).unwrap(), &root);
        assert!(installed.is_err());
        let _ = std::fs::remove_dir_all(root);
    }
}
