//! `SSH_ASKPASS`: how the system's `ssh` asks its questions through this
//! app's dialogs.
//!
//! A login `ssh` makes in the background has no terminal to ask on. It
//! runs the program `SSH_ASKPASS` names, with the question as its one
//! argument, and reads the answer from its output. That program is this
//! app's own executable: started with [`SOCKET`] in its environment it is
//! not the app, only a relay — it hands the question to the running app
//! over a Unix socket only this account can open, prints what comes back,
//! and exits. The app answers as it answers the built-in client: a saved
//! password, a one-time code from the seed, or a dialog.
//!
//! The wire is one JSON line each way. A request names the login it
//! belongs to by a token the app made for it; a socket reached with any
//! other token is answered with nothing.
//!
//! An `ssh` typed in a terminal here asks the same way ([`terminal`]).

use serde::{Deserialize, Serialize};

#[cfg(unix)]
pub mod terminal;

/// The socket the running app listens on.
pub const SOCKET: &str = "CORDIS_ASKPASS_SOCKET";
/// The login a question belongs to.
pub const TOKEN: &str = "CORDIS_ASKPASS_TOKEN";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub token: String,
    pub prompt: String,
    /// `SSH_ASKPASS_PROMPT=confirm`: a yes-or-no, answered by exit status.
    #[serde(default)]
    pub confirm: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    /// `None`: declined, or nobody to ask.
    pub answer: Option<String>,
    /// A line for the terminal that asked: what was filled in, or why not.
    #[serde(default)]
    pub note: Option<String>,
}

/// What a question is, read from the words `ssh` uses for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Question {
    /// A host key not yet known: `yes` trusts it.
    HostKey,
    /// A key file's passphrase, by the file's name.
    Passphrase { key: String },
    /// Anything else the server or `ssh` asks: a password, a code, a
    /// keyboard-interactive prompt — answered as the built-in client
    /// answers one. Without the `(user@host) ` `ssh` puts in front of a
    /// keyboard-interactive prompt: the text is the server's.
    Prompt { text: String },
}

impl Question {
    pub fn of(prompt: &str) -> Self {
        if prompt.contains("continue connecting (yes/no") {
            return Question::HostKey;
        }
        if let Some(rest) = prompt.trim_start().strip_prefix("Enter passphrase for ") {
            let path = rest
                .trim_start_matches("key ")
                .trim_end()
                .trim_end_matches(':')
                .trim_end_matches(" (will confirm each use)")
                .trim_matches(['\'', '"']);
            let key = path.rsplit('/').next().unwrap_or(path).to_owned();
            return Question::Passphrase { key };
        }
        Question::Prompt { text: server_prompt(prompt).to_owned() }
    }
}

/// `(user@host) Verification code: ` as the server sent it. Only that
/// shape — one word with an `@`, a parenthesis and a space — is `ssh`'s.
fn server_prompt(prompt: &str) -> &str {
    let Some((account, rest)) = prompt.strip_prefix('(').and_then(|rest| rest.split_once(") "))
    else {
        return prompt;
    };
    let ssh_s = account.contains('@') && !account.contains(char::is_whitespace);
    if ssh_s { rest } else { prompt }
}

/// The relay a terminal's `ssh` runs: `None` when it was not one that did.
/// Only the relay's own executable asks this, never the app's: the variable
/// is in the person's shell, and an app started there is an app.
#[cfg(unix)]
pub fn from_terminal() -> Option<i32> {
    let socket = std::env::var_os(terminal::SOCKET)?;
    Some(terminal::run(std::path::Path::new(&socket)))
}

/// The relay: when [`SOCKET`] is set, asks the running app and returns
/// the exit status to leave with; `None` when this process is the app.
pub fn from_environment() -> Option<i32> {
    let socket = std::env::var_os(SOCKET)?;
    let request = Request {
        token: std::env::var(TOKEN).unwrap_or_default(),
        prompt: std::env::args().nth(1).unwrap_or_default(),
        confirm: std::env::var("SSH_ASKPASS_PROMPT").is_ok_and(|kind| kind == "confirm"),
    };
    Some(match relay(std::path::Path::new(&socket), &request) {
        Ok(Response { answer: Some(answer), .. }) => {
            if !request.confirm {
                println!("{answer}");
            }
            0
        }
        Ok(Response { answer: None, .. }) => 1,
        Err(error) => {
            eprintln!("cordis askpass: {error}");
            1
        }
    })
}

#[cfg(unix)]
fn relay(socket: &std::path::Path, request: &Request) -> std::io::Result<Response> {
    use std::io::{BufRead, BufReader, Write};
    let mut stream = std::os::unix::net::UnixStream::connect(socket)?;
    let mut line = serde_json::to_string(request).map_err(std::io::Error::other)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    serde_json::from_str(&reply).map_err(std::io::Error::other)
}

#[cfg(not(unix))]
fn relay(_socket: &std::path::Path, _request: &Request) -> std::io::Result<Response> {
    Err(std::io::Error::other("askpass needs a Unix socket"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_s_questions_are_told_apart_by_its_words() {
        let host_key = "The authenticity of host '[10.0.0.4]:2222' can't be established.\n\
                        ED25519 key fingerprint is: SHA256:i5D8\n\
                        Are you sure you want to continue connecting (yes/no/[fingerprint])? ";
        assert_eq!(Question::of(host_key), Question::HostKey);
        assert_eq!(
            Question::of("Enter passphrase for key '/Users/ada/.ssh/id_lab': "),
            Question::Passphrase { key: "id_lab".into() }
        );
        assert_eq!(
            Question::of("Enter passphrase for \"/Users/ada/.ssh/id_ed25519\": "),
            Question::Passphrase { key: "id_ed25519".into() }
        );
        let prompt = |text: &str| Question::Prompt { text: text.into() };
        assert_eq!(Question::of("ada@lab's password: "), prompt("ada@lab's password: "));
        assert_eq!(Question::of("Verification code: "), prompt("Verification code: "));
        // `ssh` names the account in front of a keyboard-interactive prompt;
        // the prompt is what the server asked.
        assert_eq!(
            Question::of("(jicli594@arrhenius3.hpc.example.se) Verification code: "),
            prompt("Verification code: ")
        );
        assert_eq!(Question::of("(ada@lab) Password: "), prompt("Password: "));
        // Only that shape is `ssh`'s: a server's own parenthesis stays.
        assert_eq!(Question::of("(optional) PIN: "), prompt("(optional) PIN: "));
        assert_eq!(Question::of("(ada@lab)Code: "), prompt("(ada@lab)Code: "));
    }

    #[test]
    fn a_request_reads_back_as_written() {
        let request = Request { token: "t".into(), prompt: "Password:".into(), confirm: false };
        let line = serde_json::to_string(&request).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), request);
        let old: Request = serde_json::from_str(r#"{"token":"t","prompt":"p"}"#).unwrap();
        assert!(!old.confirm);
    }

    #[cfg(unix)]
    #[test]
    fn the_relay_hands_the_question_over_and_prints_the_answer() {
        use std::io::{BufRead, BufReader, Write};
        let dir = std::env::temp_dir().join(format!("cordis-askpass-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s");
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
            let request: Request = serde_json::from_str(&line).unwrap();
            let answer = (request.token == "t").then(|| format!("for {}", request.prompt));
            let reply = serde_json::to_string(&Response { answer, note: None }).unwrap();
            stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
        });
        let request = Request { token: "t".into(), prompt: "Password:".into(), confirm: false };
        let response = relay(&path, &request).unwrap();
        server.join().unwrap();
        assert_eq!(response.answer.as_deref(), Some("for Password:"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
