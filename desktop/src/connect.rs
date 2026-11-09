//! Dialling a host from the library: the Mac `SessionTab.dial` and
//! `AuthenticationCoordinator`.
//!
//! The credentials go in the Mac order — this device's key (from the
//! keychain, or key files), a password (typed, or saved), then whatever the
//! server asks — and every question a login has goes to the window through
//! [`Asker`], one at a time. A host key is checked against the pins and
//! `known_hosts` first; a new one is asked about, a changed one refused.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tether_desktop::dialog::{Dialog, Reply};
use tether_desktop::hosts::{self, Host};
use tether_desktop::known_hosts::{self, Verdict};
use tether_desktop::login::{self, Prompt};
use tether_desktop::split::PaneId;
use tether_desktop::totp::Totp;
use tether_ffi::{
    AuthPrompt, CancellationToken, Destination, HostIdentity, HostTrust, InteractivePrompter,
    LocalShell, LockedKey, PassphrasePrompter, Secret, Session,
};
use tokio::sync::{mpsc, oneshot};

use crate::platform::secrets;

/// What the far side is told it is talking to; the Mac app's.
pub const TERM: &str = "xterm-256color";
pub const SCROLLBACK: u32 = 10_000;
/// A question nobody answers ends the login (`IdentityModel` "No answer in time.").
const ANSWER: Duration = Duration::from_secs(90);

/// A question for the window, and where its answer goes.
pub struct Question {
    pub pane: Option<PaneId>,
    pub dialog: Dialog,
    pub answer: oneshot::Sender<Option<Reply>>,
}

/// Puts a login's questions to the window, from any thread.
#[derive(Clone)]
pub struct Asker {
    pub pane: Option<PaneId>,
    pub questions: mpsc::UnboundedSender<Question>,
}

impl Asker {
    /// The reply, or `None` when the person declined, the window went away,
    /// or nobody answered in time.
    pub async fn ask(&self, dialog: Dialog) -> Option<Reply> {
        let (answer, reply) = oneshot::channel();
        let affirm = dialog.clone();
        self.questions.send(Question { pane: self.pane, dialog, answer }).ok()?;
        let reply = tokio::time::timeout(ANSWER, reply).await.ok()?.ok()??;
        affirm.affirms(&reply).then_some(reply)
    }
}

/// A live session, and the account password a person typed during the
/// login — what a keep-password question offers.
pub struct Dialled {
    pub session: Arc<Session>,
    pub typed: Option<String>,
}

/// Why a dial failed, and whether it was the login that was refused.
pub struct Failure {
    pub reason: String,
    pub refused: bool,
}

/// What `ssh` is told to reach: the label, or the hostname (`sshTarget`).
pub fn ssh_target(host: &Host) -> String {
    let label = host.label.trim();
    if label.is_empty() { host.hostname.clone() } else { label.to_owned() }
}

/// The key files offered, by name: the bound `IdentityFile`, or the default
/// identities for a host that logs in as `ssh` does.
pub fn key_files(host: &Host) -> Vec<(String, PathBuf)> {
    let Some(home) = dirs::home_dir() else { return Vec::new() };
    let files = match &host.key_path {
        Some(path) => vec![match path.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(path),
        }],
        None if host.default_keys => hosts::default_keys(&home),
        None => Vec::new(),
    };
    files
        .into_iter()
        .filter(|path| path.is_file())
        .map(|path| {
            let name =
                path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            (name, path)
        })
        .collect()
}

/// A saved password for the host, from this device's keychain.
pub fn saved_password(host: &Host) -> Option<String> {
    secrets::read(secrets::PASSWORDS, &host.password_id).ok().flatten().filter(|p| !p.is_empty())
}

/// Whether something other than a typed password can log in: a key in the
/// keychain, a key file, or a saved password (`passwordSource`).
pub fn can_log_in(host: &Host) -> bool {
    host.key_secret.is_some() || !key_files(host).is_empty() || saved_password(host).is_some()
}

/// Keeps a password that just worked (`ConnectionDialog.keep`).
pub fn keep_password(host: &Host, password: &str) -> Result<(), String> {
    let label = format!("Tether — {}", host.address());
    secrets::write(secrets::PASSWORDS, &host.password_id, &label, password)
}

fn shell() -> LocalShell {
    LocalShell {
        directory: None,
        term: TERM.into(),
        columns: 80,
        rows: 24,
        scrollback_lines: SCROLLBACK,
        shell: None,
        history: None,
    }
}

/// A running ControlMaster for this host is a login already spent.
pub async fn master_running(host: &Host) -> bool {
    tether_ffi::ssh_master_running(ssh_target(host)).await
}

/// Logs in and opens a shell. `typed` is a password a person just gave;
/// without one, a saved password is offered unless `saved` is false — a
/// retry after a refusal asks instead.
pub async fn dial(
    host: Host,
    typed: Option<String>,
    saved: bool,
    master: bool,
    asker: Asker,
) -> Result<Dialled, Failure> {
    if let Some(problem) = host.route_problem() {
        return Err(Failure { reason: problem, refused: false });
    }
    let fail = |error: tether_ffi::TetherError, keys: &[String], refusal: Option<String>| Failure {
        refused: login::refused(&error),
        reason: refusal.unwrap_or_else(|| login::describe(&error, keys)),
    };
    if master {
        return tether_ffi::connect_over_ssh_client_cancellable(
            ssh_target(&host),
            shell(),
            CancellationToken::new(),
        )
        .await
        .map(|session| Dialled { session, typed: None })
        .map_err(|error| fail(error, &[], None));
    }
    let mut names = Vec::new();
    let mut offered = Vec::new();
    let mut offer = |pem: String, name: String| {
        let unlock = Arc::new(Unlocker { asker: asker.clone(), name: name.clone() });
        offered.push(Secret::PrivateKey { pem, passphrase: None, unlock: Some(unlock) });
        names.push(name);
    };
    // This device's key, whatever the other devices use: offered alone.
    if let Some(secret) = &host.key_secret {
        match secrets::read(secrets::CREDENTIALS, secret) {
            Ok(Some(pem)) => offer(pem, format!("{} key", host.label)),
            Ok(None) => {}
            Err(error) => eprintln!("tether-desktop: keychain: {error}"),
        }
    } else {
        for (name, path) in key_files(&host) {
            if let Ok(pem) = std::fs::read_to_string(&path) {
                offer(pem, name);
            }
        }
    }
    let password = typed.clone().or_else(|| saved.then(|| saved_password(&host)).flatten());
    // After the keys, so a key that works is used first.
    if let Some(password) = password.clone() {
        offered.push(Secret::Password { password });
    }
    let code = host.otp.as_ref().and_then(|otp| {
        let seed = secrets::read(secrets::CREDENTIALS, &otp.secret).ok().flatten()?;
        Some((otp.prompt.clone(), Totp::stored(&seed)?))
    });
    let prompter = Arc::new(Prompter {
        asker: asker.clone(),
        password,
        code,
        state: Mutex::new(Rounds::default()),
    });
    offered.push(Secret::Interactive { prompter: prompter.clone() });
    let refusal = Arc::new(Mutex::new(None));
    let trust = Arc::new(Trust { asker, refusal: refusal.clone() });
    let destination = Destination {
        host: host.hostname.clone(),
        port: host.port,
        user: host.username.clone(),
        term: TERM.into(),
        columns: 80,
        rows: 24,
        scrollback_lines: SCROLLBACK,
        history: None,
    };
    let dialled = tether_ffi::connect_cancellable(
        destination,
        trust,
        offered,
        Vec::new(),
        CancellationToken::new(),
    )
    .await;
    let typed_in_round = prompter.state.lock().ok().and_then(|state| state.typed.clone());
    dialled.map(|session| Dialled { session, typed: typed.or(typed_in_round) }).map_err(|error| {
        let refusal = refusal.lock().ok().and_then(|reason| reason.clone());
        fail(error, &names, refusal)
    })
}

/// `KnownHosts.verdict`, and the Trust question for a key never seen.
struct Trust {
    asker: Asker,
    /// Why a changed key was refused, for the failure the person is shown.
    refusal: Arc<Mutex<Option<String>>>,
}

#[async_trait::async_trait]
impl HostTrust for Trust {
    async fn trusts(&self, host: HostIdentity) -> bool {
        let pins_path = known_hosts::pins_path();
        let pins = pins_path.as_deref().map(known_hosts::read).unwrap_or_default();
        let system =
            known_hosts::system_path().as_deref().map(known_hosts::read).unwrap_or_default();
        match known_hosts::verdict(
            &pins,
            &system,
            &host.host,
            host.port,
            &host.algorithm,
            &host.fingerprint,
        ) {
            Verdict::Trusted => true,
            Verdict::Changed(reason) => {
                if let Ok(mut refusal) = self.refusal.lock() {
                    *refusal = Some(reason);
                }
                false
            }
            Verdict::Unknown => {
                let question =
                    login::trust(&host.host, host.port, &host.algorithm, &host.fingerprint);
                if self.asker.ask(question).await.is_none() {
                    return false;
                }
                if let Some(path) = pins_path {
                    let current = known_hosts::read(&path);
                    let pins = known_hosts::remembered(
                        &current,
                        &host.host,
                        host.port,
                        &host.algorithm,
                        &host.fingerprint,
                    );
                    if let Err(error) = std::fs::create_dir_all(path.parent().unwrap_or(&path))
                        .and_then(|()| std::fs::write(&path, pins))
                    {
                        eprintln!("tether-desktop: known hosts: {error}");
                    }
                }
                true
            }
        }
    }
}

/// Keyboard-interactive rounds (`AuthenticationCoordinator.answer`): what
/// this device can answer it answers — the account password, or the code
/// for the exact prompt a seed is for, alone in its round — and the rest is
/// one question. An answer given without asking that is asked for again
/// was refused, so the next time the person is asked.
struct Prompter {
    asker: Asker,
    password: Option<String>,
    code: Option<(String, Totp)>,
    state: Mutex<Rounds>,
}

#[derive(Default)]
struct Rounds {
    /// Prompt titles answered without asking last round.
    saved: Vec<String>,
    /// An account password the person typed.
    typed: Option<String>,
}

impl Prompter {
    fn saved_answer(&self, prompt: &Prompt, alone: bool) -> Option<String> {
        if let Some(password) = &self.password
            && login::is_account_password(prompt)
        {
            return Some(password.clone());
        }
        let (wanted, seed) = self.code.as_ref()?;
        (alone && !prompt.echo && prompt.text == *wanted).then(|| seed.now())
    }
}

#[async_trait::async_trait]
impl InteractivePrompter for Prompter {
    async fn answer(&self, instruction: String, prompts: Vec<AuthPrompt>) -> Vec<String> {
        let prompts: Vec<Prompt> =
            prompts.into_iter().map(|p| Prompt { text: p.text, echo: p.echo }).collect();
        if prompts.is_empty() {
            return Vec::new();
        }
        let titles: Vec<String> = prompts.iter().map(login::title_of).collect();
        let refused: Vec<String> =
            self.state.lock().map(|state| state.saved.clone()).unwrap_or_default();
        let mut answers = vec![String::new(); prompts.len()];
        let mut open = Vec::new();
        let mut saved = Vec::new();
        let alone = prompts.len() == 1;
        for (index, prompt) in prompts.iter().enumerate() {
            let answer = (!refused.contains(&titles[index]))
                .then(|| self.saved_answer(prompt, alone))
                .flatten();
            match answer {
                Some(answer) => {
                    answers[index] = answer;
                    saved.push(titles[index].clone());
                }
                None => open.push(index),
            }
        }
        if !open.is_empty() {
            let asked: Vec<Prompt> = open.iter().map(|index| prompts[*index].clone()).collect();
            let notice = open
                .iter()
                .any(|index| refused.contains(&titles[*index]))
                .then_some("Enter your code manually.");
            let Some(reply) = self.asker.ask(login::prompts(&asked, &instruction, notice)).await
            else {
                return Vec::new();
            };
            if reply.values.len() != open.len() {
                return Vec::new();
            }
            for (index, value) in open.iter().zip(reply.values) {
                if login::is_account_password(&prompts[*index])
                    && !value.is_empty()
                    && let Ok(mut state) = self.state.lock()
                {
                    state.typed = Some(value.clone());
                }
                answers[*index] = value;
            }
        }
        if let Ok(mut state) = self.state.lock() {
            state.saved = saved;
        }
        answers
    }
}

/// A key's passphrase, asked by the key's file name.
struct Unlocker {
    asker: Asker,
    name: String,
}

#[async_trait::async_trait]
impl PassphrasePrompter for Unlocker {
    async fn passphrase(&self, key: LockedKey, attempt: u32) -> Option<String> {
        let question = login::passphrase(&self.name, key.fingerprint.as_deref(), attempt);
        self.asker.ask(question).await.and_then(|reply| reply.values.into_iter().next())
    }
}

/// Another terminal on a host already logged in to: a second channel on its
/// lease (`TabSet.open(host, on:)`).
pub async fn on_lease(session: Arc<Session>) -> Option<Arc<Session>> {
    let connection = session.connection()?;
    connection
        .open_shell(TERM.into(), 80, 24, SCROLLBACK, None, CancellationToken::new())
        .await
        .ok()
}
