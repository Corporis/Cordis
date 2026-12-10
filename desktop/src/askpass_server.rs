//! The running app's end of `askpass` (`cordis_desktop_core::askpass`): one Unix
//! socket, in this account's own temporary directory and open to this
//! account alone, that hands each question to the login it belongs to.
//!
//! A login holds a [`Registration`] while `ssh` may ask; its token routes
//! the questions, and dropping it ends them. A question for no login is
//! answered with nothing, which `ssh` takes as a refusal.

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
fn relay() -> Result<std::path::PathBuf, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let helper = executable.with_file_name(if cfg!(windows) {
        "cordis-askpass.exe"
    } else {
        "cordis-askpass"
    });
    Ok(if helper.is_file() { helper } else { executable })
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
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    if BufReader::new(read.take(LONGEST)).read_line(&mut line).await.is_err() {
        return;
    }
    let response = match serde_json::from_str::<Request>(&line) {
        Ok(request) => {
            let answers =
                server.logins.lock().ok().and_then(|logins| logins.get(&request.token).cloned());
            match answers {
                Some(answers) => {
                    Response { answer: answers.answer(request.prompt, request.confirm).await }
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
