//! The running app's end of `askpass` (`cordis_desktop_core::askpass`): one Unix
//! socket, in this account's own temporary directory and open to this
//! account alone, that hands each question to the login it belongs to.
//!
//! A login holds a [`Registration`] while `ssh` may ask; its token routes
//! the questions, and dropping it ends them. A question for no login is
//! answered with nothing, which `ssh` takes as a refusal. An `ssh` typed in
//! a terminal here has no login of Cordis's: `connect::terminal_fill`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use cordis_desktop_core::askpass::{self, Request, Response};

/// The longest question read: `ssh`'s host-key notice is a few hundred bytes.
const LONGEST: u64 = 64 * 1024;

/// What answers one login's questions.
#[async_trait::async_trait]
pub(crate) trait Answers: Send + Sync {
    /// `None` declines. `confirm` is a yes-or-no, where `Some` is yes.
    async fn answer(&self, prompt: String, confirm: bool) -> Option<String>;
}

struct Server {
    path: PathBuf,
    logins: Mutex<HashMap<String, Arc<dyn Answers>>>,
}

static SERVER: OnceLock<Result<Arc<Server>, String>> = OnceLock::new();

/// A login's questions, routed to it while this is held.
pub(crate) struct Registration {
    server: Arc<Server>,
    token: String,
}

impl Registration {
    /// What `ssh` is started with so it asks here: the relay, forced even
    /// with no display, and which login it asks for.
    pub(crate) fn environment(&self) -> Result<Vec<(String, String)>, String> {
        let relay = relay()?;
        Ok(vec![
            ("SSH_ASKPASS".into(), relay.to_string_lossy().into_owned()),
            ("SSH_ASKPASS_REQUIRE".into(), "force".into()),
            (askpass::SOCKET.into(), self.server.path.to_string_lossy().into_owned()),
            (askpass::TOKEN.into(), self.token.clone()),
        ])
    }
}

/// The relay `ssh` runs: the bundle's `cordis-askpass` beside this
/// executable, which a sandboxed app needs (`cordis-askpass.rs`); this
/// executable itself where there is none, as `cargo run` and Windows are.
fn relay() -> Result<PathBuf, String> {
    helper().map_or_else(|| std::env::current_exe().map_err(|error| error.to_string()), Ok)
}

/// The relay's own executable, where there is one.
pub(crate) fn helper() -> Option<PathBuf> {
    let name = if cfg!(windows) { "cordis-askpass.exe" } else { "cordis-askpass" };
    let helper = std::env::current_exe().ok()?.with_file_name(name);
    helper.is_file().then_some(helper)
}

/// Where a terminal's `ssh` asks, listening from now on: one name whichever
/// launch answers there, because a `tmux` started in a terminal keeps what
/// it was told. Must be called on the session runtime, as [`register`].
#[cfg(target_os = "macos")]
pub(crate) fn terminal_socket() -> Result<PathBuf, String> {
    let server = SERVER.get_or_init(start).clone()?;
    let name = std::env::temp_dir().join("cordis-terminal-askpass.sock");
    point(&name, &server.path).map_err(|error| format!("{}: {error}", name.display()))?;
    Ok(name)
}

/// Makes `name` a link to `path`, in one step where it was one to another.
#[cfg(target_os = "macos")]
fn point(name: &std::path::Path, path: &std::path::Path) -> std::io::Result<()> {
    if std::fs::read_link(name).is_ok_and(|to| to == path) {
        return Ok(());
    }
    let staged = name.with_extension(uuid::Uuid::new_v4().simple().to_string());
    std::os::unix::fs::symlink(path, &staged)?;
    std::fs::rename(&staged, name).inspect_err(|_| {
        let _ = std::fs::remove_file(&staged);
    })
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Ok(mut logins) = self.server.logins.lock() {
            logins.remove(&self.token);
        }
    }
}

/// Routes questions for `answers` until the registration is dropped. Must
/// be called on the session runtime: the socket is served there.
pub(crate) fn register(answers: Arc<dyn Answers>) -> Result<Registration, String> {
    let server = SERVER.get_or_init(start).clone()?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    server
        .logins
        .lock()
        .map_err(|_| "askpass is unavailable".to_owned())?
        .insert(token.clone(), answers);
    Ok(Registration { server, token })
}

fn start() -> Result<Arc<Server>, String> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::temp_dir().join(format!("cordis-askpass-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = tokio::net::UnixListener::bind(&path)
        .map_err(|error| format!("askpass socket {}: {error}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .map_err(|error| format!("askpass socket {}: {error}", path.display()))?;
    let server = Arc::new(Server { path, logins: Mutex::new(HashMap::new()) });
    let serving = server.clone();
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    tokio::spawn(serve(serving.clone(), stream));
                }
                Err(error) => {
                    eprintln!("cordis-desktop: askpass: {error}");
                    return;
                }
            }
        }
    });
    Ok(server)
}

async fn serve(server: Arc<Server>, stream: tokio::net::UnixStream) {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    #[cfg(target_os = "macos")]
    let peer = stream.peer_cred().ok().and_then(|peer| u32::try_from(peer.pid()?).ok());
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    if BufReader::new(read.take(LONGEST)).read_line(&mut line).await.is_err() {
        return;
    }
    let response = match serde_json::from_str::<Request>(&line) {
        #[cfg(target_os = "macos")]
        Ok(request) if request.token == askpass::terminal::TOKEN => {
            crate::connect::terminal_fill::answer(peer, &request).await
        }
        Ok(request) => {
            let answers =
                server.logins.lock().ok().and_then(|logins| logins.get(&request.token).cloned());
            match answers {
                Some(answers) => {
                    let answer = answers.answer(request.prompt, request.confirm).await;
                    Response { answer, note: None }
                }
                None => Response::default(),
            }
        }
        Err(_) => Response::default(),
    };
    let Ok(mut reply) = serde_json::to_string(&response) else { return };
    reply.push('\n');
    let _ = write.write_all(reply.as_bytes()).await;
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::io::{BufRead, BufReader, Write};

    /// A `tmux` told the name by one launch reaches the next.
    #[test]
    fn a_terminal_s_socket_keeps_its_name_from_launch_to_launch() {
        let folder = std::env::temp_dir().join(format!("cordis-point-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let name = folder.join("terminal.sock");
        for launch in ["one", "two", "two"] {
            let path = folder.join(launch);
            let _ = std::fs::remove_file(&path);
            let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
            super::point(&name, &path).unwrap();
            let mut client = std::os::unix::net::UnixStream::connect(&name).unwrap();
            let (mut served, _) = listener.accept().unwrap();
            writeln!(served, "{launch}").unwrap();
            let mut line = String::new();
            BufReader::new(&mut client).read_line(&mut line).unwrap();
            assert_eq!(line.trim(), launch);
        }
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 3, "nothing staged is left");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
