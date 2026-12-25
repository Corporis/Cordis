//! The system's `ssh`, typed in a terminal, asking through the relay: what
//! the app answers it takes, and what it does not is asked in the terminal.
//!
//! `ssh` runs where it cannot read or write this account's `~/.ssh`.
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cordis_core::local_shell::{Command, Output, Shell, WindowSize};
use cordis_desktop_core::askpass::{Request, Response, terminal};
use cordis_desktop_core::terminal_ssh::{self, Asking};
use russh::keys::{Algorithm, PrivateKey};
use russh::server::{Auth, Handler, Response as Answers};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const RELAY: &str = env!("CARGO_BIN_EXE_cordis-askpass");
const SSH: &str = "/usr/bin/ssh";
const CODE: &str = "246810";
const STALE: &str = "135790";
const LIMIT: Duration = Duration::from_secs(20);

/// A host that wants one code, and keeps what it was given.
struct CodeHost(Arc<Mutex<Vec<String>>>);

impl Handler for CodeHost {
    type Error = russh::Error;

    async fn auth_keyboard_interactive(
        &mut self,
        _: &str,
        _: &str,
        response: Option<Answers<'_>>,
    ) -> Result<Auth, Self::Error> {
        let Some(mut answers) = response else {
            return Ok(Auth::Partial {
                name: "".into(),
                instructions: "".into(),
                prompts: vec![("Verification code: ".into(), false)].into(),
            });
        };
        let given = answers.next().map(|answer| String::from_utf8_lossy(&answer).into_owned());
        let given = given.unwrap_or_default();
        self.0.lock().unwrap().push(given.clone());
        if given == CODE {
            return Ok(Auth::Accept);
        }
        Ok(Auth::Reject { proceed_with_methods: None, partial_success: false })
    }
}

async fn host() -> (u16, Arc<Mutex<Vec<String>>>) {
    let given = Arc::new(Mutex::new(Vec::new()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = Arc::new(russh::server::Config {
        auth_rejection_time: Duration::ZERO,
        keys: vec![PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()],
        ..Default::default()
    });
    let kept = given.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let (config, host) = (config.clone(), CodeHost(kept.clone()));
            tokio::spawn(async move {
                if let Ok(session) = russh::server::run_stream(config, socket, host).await {
                    let _ = session.await;
                }
            });
        }
    });
    (port, given)
}

/// Which `ssh` asked, each time one did.
type Asked = Arc<Mutex<Vec<Option<Asking>>>>;

/// The app's end: answers each question with the next of `answers`, and
/// keeps who asked it.
fn app(path: &Path, answers: Vec<Response>) -> Asked {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let kept = asked.clone();
    let listener = tokio::net::UnixListener::bind(path).unwrap();
    tokio::spawn(async move {
        for answer in answers {
            let (mut stream, _) = listener.accept().await.unwrap();
            let peer = u32::try_from(stream.peer_cred().unwrap().pid().unwrap()).unwrap();
            let mut line = String::new();
            BufReader::new(&mut stream).read_line(&mut line).await.unwrap();
            let request: Request = serde_json::from_str(&line).unwrap();
            assert_eq!(request.token, terminal::TOKEN);
            let asking = terminal_ssh::asking(peer, Path::new(RELAY), Path::new(SSH));
            kept.lock().unwrap().push(asking);
            let reply = serde_json::to_string(&answer).unwrap() + "\n";
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    asked
}

/// A shell in a terminal, whose `ssh` asks at `socket`.
struct Terminal {
    shell: Shell,
    seen: String,
}

impl Terminal {
    fn open(socket: &Path) -> Self {
        let command = Command::new("/bin/sh")
            .env("PS1", "$ ")
            .env("SSH_ASKPASS", RELAY)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env(terminal::SOCKET, socket.to_string_lossy());
        let shell = Shell::open(command, WindowSize::new(200, 40)).unwrap();
        Self { shell, seen: String::new() }
    }

    async fn enter(&mut self, text: &str) {
        self.shell.write(text.as_bytes().to_vec()).await.unwrap();
    }

    /// Reads until `text` appears after what was read before it.
    async fn wait_for(&mut self, text: &str) -> String {
        let found = tokio::time::timeout(LIMIT, async {
            loop {
                if let Some(at) = self.seen.find(text) {
                    let rest = self.seen.split_off(at + text.len());
                    return std::mem::replace(&mut self.seen, rest);
                }
                match self.shell.next_output().await {
                    Some(Output::Bytes(bytes)) => {
                        self.seen.push_str(&String::from_utf8_lossy(&bytes));
                    }
                    Some(_) => {}
                    None => panic!("the terminal ended before {text:?}: {:?}", self.seen),
                }
            }
        })
        .await;
        found.unwrap_or_else(|_| panic!("no {text:?} in {:?}", self.seen))
    }
}

/// `ssh` with this account's own configuration, keys and known hosts out
/// of its reach.
fn ssh(port: u16) -> String {
    let home = std::env::var("HOME").unwrap();
    let rules = format!(
        "(version 1)(allow default)(deny file-read* file-write* (subpath \"{home}/.ssh\"))"
    );
    format!("sandbox-exec -p '{rules}' {SSH} -N -p {port} -l ada 127.0.0.1\r")
}

fn socket(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("typed-{name}-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn left() -> Response {
    Response::default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_code_logs_in_and_one_refused_is_asked_for_in_the_terminal() {
    let (port, given) = host().await;
    let path = socket("fill");
    let filled = Response { answer: Some(STALE.into()), note: Some("Filled for lab.".into()) };
    let asked = app(&path, vec![left(), filled, left()]);
    let mut terminal = Terminal::open(&path);
    terminal.enter(&ssh(port)).await;

    // The host's key, which nobody here has seen, is asked about in the
    // terminal, and the answer to it is seen as it is typed.
    terminal.wait_for("continue connecting (yes/no/[fingerprint])? ").await;
    terminal.enter("yes\r").await;
    terminal.wait_for("yes").await;
    // The code is filled in, and said to be; the host refuses it.
    terminal.wait_for("Filled for lab.").await;
    // The next is typed, and not seen.
    terminal.wait_for("Verification code: ").await;
    terminal.enter(&format!("{CODE}\r")).await;
    tokio::time::timeout(LIMIT, async {
        while given.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the typed code reached the host");
    assert_eq!(*given.lock().unwrap(), [STALE, CODE]);

    // Logged in, `ssh -N` stays until it is stopped.
    terminal.enter("\u{3}").await;
    terminal.enter("echo o''ver\r").await;
    let since = terminal.wait_for("over").await;
    assert!(!since.contains(CODE) && !since.contains(STALE), "{since:?}");

    let asked = asked.lock().unwrap();
    let runs: Vec<_> = asked.iter().map(|asking| asking.clone().expect("ssh asks")).collect();
    assert_eq!(runs[0].command.target, "127.0.0.1");
    assert_eq!(runs[0].command.route, ["-p", &port.to_string(), "-l", "ada"]);
    assert!(runs.iter().all(|asking| asking.run == runs[0].run), "one run of ssh");
    let _ = std::fs::remove_file(&path);
}

/// With nobody at the socket the terminal is asked, and a control-C there
/// ends `ssh` and leaves the terminal showing what is typed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_app_the_terminal_asks_and_control_c_ends_it() {
    let (port, given) = host().await;
    let mut terminal = Terminal::open(&socket("gone"));
    terminal.enter(&ssh(port)).await;
    terminal.wait_for("continue connecting (yes/no/[fingerprint])? ").await;
    terminal.enter("yes\r").await;
    terminal.wait_for("Verification code: ").await;
    terminal.enter("12\u{3}").await;
    terminal.wait_for("$ ").await;
    terminal.enter("stty -a | grep -o ' [-]*echo ' ; echo o''ver\r").await;
    let settings = terminal.wait_for("over").await;
    assert!(settings.contains(" echo ") && !settings.contains(" -echo "), "{settings:?}");
    assert!(given.lock().unwrap().is_empty());
}
