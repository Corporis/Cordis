//! The Files app's extension, over SFTP (Decisions/0037).
//!
//! The extension is Swift (`apple/Extensions/FileProvider`); everything it
//! does to a host is here, behind one C entry point: a JSON request in, a
//! JSON reply out. A request carries the snapshot the desktop keeps for the
//! extension (`cordis_desktop_core::shared_hosts`), the host it is for, the
//! secrets the snapshot names for that host — read from the keychain by
//! the extension — and one operation on a path.
//!
//! A login here asks nothing. A host key this device has not trusted, or a
//! question the saved answers do not cover, fails with the words that send
//! the person to the app, which can ask.
//!
//! A path is the far side's, absolute; the empty path is the login's home,
//! the folder the Files app opens on.

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use cordis_core::files::{Entry, Error as FilesError, Kind};
use cordis_core::ssh::{Endpoint, SshError};
use cordis_core::{CancellationToken, Connection, Credential, Dial, DialError, RemoteFiles};
use cordis_desktop_core::intents::open_cordis;
use cordis_desktop_core::shared_hosts::{Item, Pinned, SharedHost, Snapshot, Unattended};
use cordis_desktop_core::totp::Totp;
use serde::Deserialize;
use serde_json::{Value, json};

/// A keychain item the snapshot names, as the extension read it.
#[derive(Deserialize)]
pub struct Secret {
    pub service: String,
    pub account: String,
    pub value: String,
}

#[derive(Deserialize)]
pub struct Request {
    pub snapshot: Snapshot,
    pub host: String,
    #[serde(default)]
    pub secrets: Vec<Secret>,
    #[serde(flatten)]
    pub op: Op,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Op {
    /// Where the home is, as the far side names it.
    Home,
    /// What one path is.
    Stat {
        path: String,
    },
    /// What is in a folder.
    List {
        path: String,
    },
    /// A file's bytes, copied to `into` on this device.
    Fetch {
        path: String,
        into: String,
    },
    /// A file on this device put at `path`; one already there is replaced
    /// only when `replace` says so.
    Upload {
        file: String,
        path: String,
        replace: bool,
    },
    MakeDirectory {
        path: String,
    },
    Rename {
        from: String,
        to: String,
    },
    /// A file, or a folder and everything in it when `recursive`.
    Remove {
        path: String,
        recursive: bool,
    },
}

/// Why an operation failed, as the extension tells the Files app.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// Only the app can go on: it would have to ask something.
    App(String),
    Missing(String),
    Exists(String),
    Denied(String),
    Unreachable(String),
    Other(String),
}

impl Failure {
    fn reply(&self) -> Value {
        let (kind, text) = match self {
            Self::App(text) => ("app", text),
            Self::Missing(text) => ("missing", text),
            Self::Exists(text) => ("exists", text),
            Self::Denied(text) => ("denied", text),
            Self::Unreachable(text) => ("unreachable", text),
            Self::Other(text) => ("other", text),
        };
        json!({ "error": text, "kind": kind })
    }
}

impl From<FilesError> for Failure {
    fn from(error: FilesError) -> Self {
        let text = error.to_string();
        match error {
            FilesError::NotFound { .. } => Self::Missing(text),
            FilesError::Exists { .. } => Self::Exists(text),
            FilesError::PermissionDenied { .. } => Self::Denied(text),
            FilesError::Disconnected { .. } => Self::Unreachable(text),
            _ => Self::Other(text),
        }
    }
}

/// A host's file session, kept between requests while it lasts.
struct Open {
    host: SharedHost,
    files: Arc<RemoteFiles>,
    home: String,
}

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("the extension's runtime")
    })
}

fn open() -> &'static Mutex<HashMap<String, Open>> {
    static OPEN: OnceLock<Mutex<HashMap<String, Open>>> = OnceLock::new();
    OPEN.get_or_init(Mutex::default)
}

/// One request, answered: `{"value": …}` or `{"error": …, "kind": …}`.
pub fn handle(text: &str) -> Value {
    let request: Request = match serde_json::from_str(text) {
        Ok(request) => request,
        Err(error) => return Failure::Other(format!("Not a request: {error}")).reply(),
    };
    match runtime().block_on(answer(request)) {
        Ok(value) => json!({ "value": value }),
        Err(failure) => failure.reply(),
    }
}

async fn answer(request: Request) -> Result<Value, Failure> {
    let Some(host) = request.snapshot.host(&request.host).cloned() else {
        return Err(Failure::App(open_cordis(&request.host)));
    };
    // A session that ended since the last request is opened again, once.
    for attempt in 0..2 {
        let (files, home) = files_for(&request, &host).await?;
        match perform(&files, &home, &request.op).await {
            Err(Failure::Unreachable(_)) if attempt == 0 => forget(&host.id),
            outcome => return outcome,
        }
    }
    unreachable!("the second attempt returns")
}

fn forget(host: &str) {
    if let Ok(mut open) = open().lock() {
        open.remove(host);
    }
}

async fn files_for(
    request: &Request,
    host: &SharedHost,
) -> Result<(Arc<RemoteFiles>, String), Failure> {
    let kept = open().lock().ok().and_then(|open| {
        let kept = open.get(&host.id).filter(|kept| kept.host == *host)?;
        Some((Arc::clone(&kept.files), kept.home.clone()))
    });
    if let Some(kept) = kept {
        return Ok(kept);
    }
    let connection = log_in(&request.snapshot, host, &request.secrets).await?;
    let files = connection.files().await.map_err(|error| Failure::Other(error.to_string()))?;
    let home = files.home().await?;
    let files = Arc::new(files);
    if let Ok(mut open) = open().lock() {
        let kept = Open { host: host.clone(), files: Arc::clone(&files), home: home.clone() };
        open.insert(host.id.clone(), kept);
    }
    Ok((files, home))
}

/// A login with what this device keeps for `host`, asking nothing.
async fn log_in(
    snapshot: &Snapshot,
    host: &SharedHost,
    secrets: &[Secret],
) -> Result<Connection, Failure> {
    let read = |item: &Item| {
        secrets
            .iter()
            .find(|secret| secret.service == item.service && secret.account == item.account)
            .map(|secret| secret.value.clone())
            .filter(|value| !value.is_empty())
    };
    let key = |pem: String, certificate: Option<String>| Credential::PrivateKey {
        pem,
        passphrase: None,
        unlock: None,
        certificate,
    };
    let mut credentials: Vec<Credential> =
        host.key.as_ref().and_then(read).map(|pem| key(pem, None)).into_iter().collect();
    credentials
        .extend(host.key_files.iter().map(|file| key(file.pem.clone(), file.certificate.clone())));
    let password = read(&host.password);
    if let Some(password) = &password {
        credentials.push(Credential::Password(password.clone()));
    }
    let code = host
        .code
        .as_ref()
        .and_then(|code| Some((code.prompt.clone(), Totp::stored(&read(&code.seed)?)?)));
    let unattended = Arc::new(Unattended { password, code, asked: AtomicBool::new(false) });
    credentials.push(Credential::Interactive(unattended.clone()));
    let pinned = Arc::new(Pinned::new(snapshot));
    let dial = Dial::new(Endpoint::new(host.hostname.clone(), host.port), host.username.clone())
        .verifier(pinned.clone());
    match dial.authenticate(credentials).await {
        Ok(session) => Ok(Connection::Remote(session)),
        Err(error) => {
            let questioned =
                pinned.unknown.load(Ordering::Relaxed) || unattended.asked.load(Ordering::Relaxed);
            Err(match error {
                _ if questioned => Failure::App(open_cordis(&host.name)),
                DialError::Refused { .. }
                | DialError::Unusable { .. }
                | DialError::MoreFactorsNeeded { .. }
                | DialError::NothingToOffer => Failure::App(open_cordis(&host.name)),
                DialError::Ssh(SshError::Unreachable { .. }) => {
                    Failure::Unreachable(error.to_string())
                }
                error => Failure::Other(error.to_string()),
            })
        }
    }
}

/// `path` as the far side has it: the empty path is the home.
fn absolute(home: &str, path: &str) -> String {
    if path.is_empty() { home.to_owned() } else { path.to_owned() }
}

/// The folder `path` is in, named as the extension names it.
fn parent_of(home: &str, path: &str) -> String {
    let parent = match path.trim_end_matches('/').rsplit_once('/') {
        Some(("", _)) | None => "/",
        Some((parent, _)) => parent,
    };
    if parent == home { String::new() } else { parent.to_owned() }
}

/// An entry as the Files app is told it, under the name it is known by.
fn item(home: &str, path: &str, entry: &Entry) -> Value {
    let kind = match entry.kind {
        Kind::File => "file",
        Kind::Directory => "directory",
        Kind::Link => "link",
        Kind::Other => "other",
    };
    let (id, parent) = if path == home {
        (String::new(), String::new())
    } else {
        (path.to_owned(), parent_of(home, path))
    };
    json!({
        "id": id,
        "parent": parent,
        "name": entry.name,
        "kind": kind,
        "size": entry.size,
        "modified": entry.modified,
        "permissions": entry.permissions,
    })
}

async fn perform(files: &RemoteFiles, home: &str, op: &Op) -> Result<Value, Failure> {
    let never = CancellationToken::new();
    let stat = async |path: &str| -> Result<Value, Failure> {
        Ok(item(home, path, &files.stat(path).await?))
    };
    match op {
        Op::Home => Ok(Value::String(home.to_owned())),
        Op::Stat { path } => stat(&absolute(home, path)).await,
        Op::List { path } => {
            let folder = absolute(home, path);
            let entries = files.list(&folder, &never).await?;
            let listed = entries
                .iter()
                .filter(|entry| entry.name != "." && entry.name != "..")
                .map(|entry| {
                    let path = format!("{}/{}", folder.trim_end_matches('/'), entry.name);
                    item(home, &path, entry)
                })
                .collect();
            Ok(Value::Array(listed))
        }
        Op::Fetch { path, into } => {
            let path = absolute(home, path);
            files.download(&path, into, |_| {}, &never).await?;
            stat(&path).await
        }
        Op::Upload { file, path, replace } => {
            files.upload(file, path, *replace, |_| {}, &never).await?;
            stat(path).await
        }
        Op::MakeDirectory { path } => {
            files.make_directory(path).await?;
            stat(path).await
        }
        Op::Rename { from, to } => {
            files.rename(from, to, false).await?;
            stat(to).await
        }
        Op::Remove { path, recursive } => {
            if *recursive {
                files.remove_tree(path, &never).await?;
            } else {
                files.remove(path).await?;
            }
            Ok(Value::Null)
        }
    }
}

/// The extension's one entry point: `request` is JSON text; the reply is
/// JSON text the caller hands back to [`cordis_file_provider_free`].
/// Blocks until the operation is done.
///
/// # Safety
/// `request` is null or a NUL-terminated string that lives for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cordis_file_provider_v1(request: *const c_char) -> *mut c_char {
    let reply = if request.is_null() {
        Failure::Other("No request.".into()).reply()
    } else {
        // SAFETY: the caller passes a NUL-terminated string (above).
        handle(&unsafe { CStr::from_ptr(request) }.to_string_lossy())
    };
    CString::new(reply.to_string()).unwrap_or_default().into_raw()
}

/// Frees a reply of [`cordis_file_provider_v1`].
///
/// # Safety
/// `reply` is null or a reply not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cordis_file_provider_free(reply: *mut c_char) {
    if !reply.is_null() {
        // SAFETY: made by `CString::into_raw` above, freed once.
        drop(unsafe { CString::from_raw(reply) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> String {
        let dir = std::env::temp_dir()
            .join(format!("cordis-file-provider-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(dir).unwrap().to_string_lossy().into_owned()
    }

    #[test]
    fn a_request_names_its_operation() {
        let request: Request = serde_json::from_str(
            r#"{"snapshot": {"hosts": [], "pins": "[]", "system": ""}, "host": "lab",
                "op": "upload", "file": "/tmp/a", "path": "/srv/a", "replace": false}"#,
        )
        .unwrap();
        assert_eq!(
            request.op,
            Op::Upload { file: "/tmp/a".into(), path: "/srv/a".into(), replace: false }
        );
    }

    #[test]
    fn a_host_not_shared_sends_the_person_to_the_app() {
        let reply = handle(
            r#"{"snapshot": {"hosts": [], "pins": "[]", "system": ""}, "host": "lab",
                "op": "list", "path": ""}"#,
        );
        assert_eq!(reply["kind"], "app");
        assert_eq!(reply["error"], open_cordis("lab"));
    }

    #[test]
    fn the_home_is_the_root_and_a_path_names_its_folder() {
        assert_eq!(absolute("/home/ada", ""), "/home/ada");
        assert_eq!(parent_of("/home/ada", "/home/ada/notes"), "");
        assert_eq!(parent_of("/home/ada", "/home/ada/notes/a.txt"), "/home/ada/notes");
        assert_eq!(parent_of("/home/ada", "/etc"), "/");
    }

    #[tokio::test]
    async fn a_folder_is_listed_written_renamed_and_emptied() {
        let files = Connection::Local(Default::default()).files().await.unwrap();
        let home = scratch("home");
        let here = scratch("here");
        let source = format!("{here}/note.txt");
        std::fs::write(&source, "kept").unwrap();

        let made = perform(&files, &home, &Op::MakeDirectory { path: format!("{home}/box") })
            .await
            .unwrap();
        assert_eq!(
            (made["id"].as_str(), made["parent"].as_str()),
            (Some(&*format!("{home}/box")), Some(""))
        );
        let path = format!("{home}/box/note.txt");
        let upload = Op::Upload { file: source.clone(), path: path.clone(), replace: false };
        let sent = perform(&files, &home, &upload).await.unwrap();
        assert_eq!(sent["parent"], format!("{home}/box"));
        assert_eq!(sent["size"], 4);
        let again = perform(&files, &home, &upload).await;
        assert!(matches!(again, Err(Failure::Exists(_))), "{again:?}");

        let listed = perform(&files, &home, &Op::List { path: String::new() }).await.unwrap();
        assert_eq!(listed.as_array().map(Vec::len), Some(1));
        assert_eq!(listed[0]["kind"], "directory");

        let into = format!("{here}/fetched");
        let fetched = perform(&files, &home, &Op::Fetch { path: path.clone(), into: into.clone() })
            .await
            .unwrap();
        assert_eq!(fetched["name"], "note.txt");
        assert_eq!(std::fs::read_to_string(&into).unwrap(), "kept");

        let moved = format!("{home}/box/moved.txt");
        perform(&files, &home, &Op::Rename { from: path, to: moved.clone() }).await.unwrap();
        let gone = perform(&files, &home, &Op::Stat { path: format!("{home}/box/note.txt") }).await;
        assert!(matches!(gone, Err(Failure::Missing(_))), "{gone:?}");
        let removed = Op::Remove { path: format!("{home}/box"), recursive: true };
        perform(&files, &home, &removed).await.unwrap();
        let listed = perform(&files, &home, &Op::List { path: String::new() }).await.unwrap();
        assert_eq!(listed, json!([]));
        files.close().await;
        for dir in [home, here] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
