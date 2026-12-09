//! A Shortcut's request, run (Decisions/0037): a command's output, a file
//! sent, a file fetched, on a host the library names. It rides a terminal's
//! login or one kept since the last terminal closed, and logs in as a
//! terminal would when there is neither — asking nothing while the window
//! is not in front, so a login with a question says to open Cordis.

use std::time::Duration;

use cordis_core::{CancellationToken, Connection};
use cordis_desktop_core::hosts::{ConnectionMethod, Host};
use cordis_desktop_core::intents::{self, Answer, Job, Request};
use gpui::Context;
use serde_json::json;
use tokio::sync::mpsc;

use crate::connect::{self, Asker, Failure, Login};
use crate::platform;
use crate::workspace::Desktop;

/// How long a Shortcut's command may run before it is given up on: less
/// than the services wait, so the Shortcut hears why.
const COMMAND_TIME: Duration = Duration::from_secs(150);

impl Desktop {
    /// The requests waiting in the services, each started.
    pub(crate) fn take_intents(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(waiting)) = platform::apple_service(&json!({"action": "takeIntents"})) else {
            return;
        };
        for request in intents::requests(&waiting) {
            match request {
                Ok(request) => self.run_intent(request, cx),
                Err((id, reason)) if !id.is_empty() => send(&id, Err(reason)),
                Err(_) => {}
            }
        }
    }

    fn run_intent(&mut self, request: Request, cx: &mut Context<Self>) {
        let Request { id, host: named, job } = request;
        let Some(host) = self.hosts.iter().find(|host| named.names(host)).cloned() else {
            return send(&id, Err(format!("No host named {}.", named.host)));
        };
        let held = self.lease_for(&host).is_some();
        let lent = self.login_for(&host);
        let login = match lent {
            Some(_) => None,
            None => match self.headless_login(&host) {
                Ok(login) => Some(login),
                Err(problem) => return send(&id, Err(problem)),
            },
        };
        let place = host.display_name();
        let asked = self.foreground;
        let work = self.runtime.spawn(async move {
            let (connection, route) = match lent {
                Some(lent) => lent,
                None => {
                    let login = login.expect("a login when nothing was lent");
                    let dialled = connect::dial(login)
                        .await
                        .map_err(|failure| why(&failure, &place, asked))?;
                    let connection = dialled.session.connection();
                    dialled.session.close_in_place();
                    let connection =
                        connection.ok_or_else(|| format!("{place} has no login to share."))?;
                    (connection, None)
                }
            };
            let answer = perform(&connection, job).await;
            Ok::<_, String>((answer, connection, route))
        });
        cx.spawn(async move |this, cx| {
            let outcome = work.await.unwrap_or_else(|error| Err(error.to_string()));
            match outcome {
                Ok((answer, connection, route)) => {
                    send(&id, answer);
                    if !held {
                        let _ = this
                            .update(cx, |this, _| this.keep_connection(host, connection, route));
                    }
                }
                Err(problem) => send(&id, Err(problem)),
            }
        })
        .detach();
    }

    /// A login to `host` with no terminal: its questions go to the window
    /// while it is in front, and to nobody otherwise.
    fn headless_login(&self, host: &Host) -> Result<Login, String> {
        let jumps = if host.method == Some(ConnectionMethod::JumpHosts) {
            host.chain(&self.hosts)?
        } else {
            Vec::new()
        };
        let asker = if self.foreground { self.asker(None) } else { silent(&self.runtime) };
        Ok(Login {
            host: host.clone(),
            jumps,
            typed: None,
            asker,
            history: None,
            refused: self.refused.clone(),
            pin: None,
        })
    }
}

/// An asker nobody hears: every question goes unanswered, as declined.
fn silent(runtime: &tokio::runtime::Runtime) -> Asker {
    let (questions, _) = mpsc::unbounded_channel();
    Asker { pane: None, questions, runtime: runtime.handle().clone() }
}

/// Why a login failed, for the Shortcut: one that would have asked while
/// nobody was looking is a reason to open the app.
fn why(failure: &Failure, place: &str, asked: bool) -> String {
    if failure.declined && !asked { intents::open_cordis(place) } else { failure.reason.clone() }
}

async fn perform(connection: &Connection, job: Job) -> Result<Answer, String> {
    match job {
        Job::Run { command } => {
            let capture = connection
                .execute_within(&command, COMMAND_TIME)
                .await
                .map_err(|error| error.to_string())?;
            Ok(Answer::Output {
                stdout: String::from_utf8_lossy(&capture.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&capture.stderr).into_owned(),
                status: capture.status,
            })
        }
        Job::Upload { source, folder } => {
            let path = intents::upload_path(&source, &folder)
                .ok_or_else(|| "The file has no name.".to_owned())?;
            let files = connection.files().await.map_err(|error| error.to_string())?;
            let local = source.to_string_lossy();
            let sent = files.upload(&local, &path, false, |_| {}, &CancellationToken::new()).await;
            files.close().await;
            sent.map_err(|error| error.to_string())?;
            Ok(Answer::Sent { path })
        }
        Job::Download { path, into } => {
            let file = intents::download_path(&path, &into)
                .ok_or_else(|| format!("{path} is not a file."))?;
            let files = connection.files().await.map_err(|error| error.to_string())?;
            let local = file.to_string_lossy().into_owned();
            let fetched = files.download(&path, &local, |_| {}, &CancellationToken::new()).await;
            files.close().await;
            fetched.map_err(|error| error.to_string())?;
            Ok(Answer::Fetched { file })
        }
    }
}

/// The answer to `id`, handed to the services for its Shortcut.
fn send(id: &str, outcome: Result<Answer, String>) {
    if let Some(Err(error)) = platform::apple_service(&intents::answer(id, outcome)) {
        eprintln!("cordis-desktop: a Shortcut's answer was not taken: {error}");
    }
}

// These Shortcuts integration tests use a Unix login shell and local SFTP.
#[cfg(all(test, any(target_os = "macos", target_os = "ios")))]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("cordis-intents-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn a_command_s_output_and_status_come_back() {
        let ran = perform(
            &Connection::Local(Default::default()),
            Job::Run { command: "echo up; echo no >&2; exit 3".into() },
        )
        .await
        .unwrap();
        assert_eq!(
            ran,
            Answer::Output { stdout: "up\n".into(), stderr: "no\n".into(), status: Some(3) }
        );
    }

    #[tokio::test]
    async fn a_file_goes_up_under_its_name_and_comes_back_down() {
        let here = scratch("up");
        let there = scratch("there");
        let source = here.join("note.txt");
        std::fs::write(&source, "kept").unwrap();
        let folder = there.to_string_lossy().into_owned();
        let sent = perform(
            &Connection::Local(Default::default()),
            Job::Upload { source: source.clone(), folder: folder.clone() },
        )
        .await
        .unwrap();
        let path = there.join("note.txt").to_string_lossy().into_owned();
        assert_eq!(sent, Answer::Sent { path: path.clone() });
        let again =
            perform(&Connection::Local(Default::default()), Job::Upload { source, folder }).await;
        assert!(again.is_err(), "a file already there is left alone");

        let into = scratch("down");
        let fetched = perform(
            &Connection::Local(Default::default()),
            Job::Download { path, into: into.clone() },
        )
        .await
        .unwrap();
        assert_eq!(fetched, Answer::Fetched { file: into.join("note.txt") });
        assert_eq!(std::fs::read_to_string(into.join("note.txt")).unwrap(), "kept");
        for dir in [here, there, into] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
