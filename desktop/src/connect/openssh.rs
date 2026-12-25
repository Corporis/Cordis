//! Logging in with the system's OpenSSH (`cordis_desktop_core::openssh`).
//!
//! The login is `ssh`'s: it reads `~/.ssh/config`, offers the keys and the
//! agent `ssh` would, checks `~/.ssh/known_hosts`, and leaves a ControlMaster
//! behind it for Cordis sessions on the same direct route. Login questions
//! are delivered to the desktop through askpass.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cordis_core::ssh::{Challenge, Prompt, Prompter as _};
use cordis_core::{CordisError, SshClient};
use cordis_desktop_core::askpass::Question;
use cordis_desktop_core::hosts::Host;
use cordis_desktop_core::login;
use cordis_desktop_core::openssh::{self as plan, Engine, Plan, Resolved};

use super::prompter::{Prompter, Rounds, code_source};
use super::{Asker, Dialled, Failure, Launch, Login, TERM, environment, first_size, options};
use crate::askpass_server::{self, Answers};

/// Open a direct connection with its own ControlPath. An unrelated master
/// for the same alias may have been started with a different route.
pub(super) async fn dial(login: &Login) -> Result<Dialled, Failure> {
    let ssh = reach(&login.host).await;
    if ssh.master_usable().await {
        return attach(ssh, login.history.clone(), None).await;
    }
    log_in(login, ssh)
        .await
        .unwrap_or_else(|| Err(Failure::connection("OpenSSH askpass could not be started.".into())))
}

/// Whether a dial would log in through OpenSSH, which asks its own
/// questions: no password is asked for before it.
///
/// Not with this device's own key: OpenSSH cannot reach the Secure
/// Enclave, so the built-in client signs with it, as it does for a key
/// kept in the keychain (Decisions/0035).
pub(crate) fn logs_in(host: &Host) -> bool {
    host.allows_master()
        && plan::current() == Engine::OpenSsh
        && plan::unsupported(host, &[]).is_none()
        && super::device_key(host).is_none()
}

/// Keep the alias's authentication options while pinning the endpoint,
/// transport and multiplexing socket to the selected direct route.
async fn reach(host: &Host) -> SshClient {
    let mut chosen = plan::explicit(host, &[]);
    if fits(host).await {
        chosen.target = host.label.trim().to_owned();
    }
    chosen.args.extend([
        "-o".into(),
        format!("Hostname={}", host.hostname),
        "-o".into(),
        "ProxyCommand=none".into(),
        "-o".into(),
        "ProxyJump=none".into(),
    ]);
    let chosen = match own_socket() {
        Some(stem) => plan::with_own_socket(chosen, &stem),
        None => chosen,
    };
    SshClient::new(chosen.target).args(chosen.args)
}

/// Where this app's masters keep their sockets, its folder made: `None`
/// leaves the configuration's ControlPath, said in the log.
fn own_socket() -> Option<std::path::PathBuf> {
    let Some(stem) = plan::own_socket_stem() else {
        eprintln!("cordis: no home folder for this app's sockets; the configuration's are used");
        return None;
    };
    let folder = plan::socket_folder(&stem)?;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    if let Err(error) = builder.create(folder) {
        eprintln!("cordis: the socket folder {} cannot be made: {error}", folder.display());
        return None;
    }
    Some(stem)
}

/// Whether the host's label is a configuration alias for this very host.
async fn fits(host: &Host) -> bool {
    let label = host.label.trim();
    if label.is_empty() || label.starts_with('-') {
        return false;
    }
    let alias = Plan { target: label.to_owned(), args: Vec::new() };
    resolve(&alias).await.is_some_and(|resolved| plan::alias_fits(host, &resolved))
}

pub(super) async fn resolve(chosen: &Plan) -> Option<Resolved> {
    let ssh = SshClient::new(chosen.target.clone()).args(chosen.args.iter().cloned());
    let config = ssh.resolve().await?;
    Some(Resolved {
        hostname: config.hostname,
        user: config.user,
        port: config.port,
        control_path: config.control_path.is_some(),
    })
}

async fn attach(
    ssh: SshClient,
    history: Option<Launch>,
    typed: Option<String>,
) -> Result<Dialled, Failure> {
    let command = history.as_ref().and_then(|launch| launch.command.clone());
    let environment = environment(history.as_ref());
    let history = history.and_then(Launch::archive);
    ssh.connect_recorded(TERM, &environment, first_size(), options(), history, command.as_deref())
        .await
        .map(|session| Dialled { session: Arc::new(session), typed, node: None, pin: None })
        .map_err(|error| {
            let error = CordisError::ShellRefused { cause: error.cause };
            Failure::connection(login::describe(&error, &[]))
        })
}

/// `ssh -M` with this app answering its questions, then a tab on the
/// master it left. `None` when askpass cannot be set up here.
async fn log_in(request: &Login, ssh: SshClient) -> Option<Result<Dialled, Failure>> {
    let host = &request.host;
    let password = request.typed.clone().or_else(|| request.refused.saved_password(host));
    let prompter = Arc::new(Prompter {
        asker: request.asker.clone(),
        password,
        code: code_source(host),
        verified: Arc::new(Mutex::new(None)),
        place: host.display_name(),
        account: host.is_this_mac().then(|| login::this_mac_password(&host.username)),
        state: Mutex::new(Rounds::default()),
    });
    let questions = Arc::new(Questions {
        asker: request.asker.clone(),
        prompter: prompter.clone(),
        place: (host.hostname.clone(), host.port),
        declined: AtomicBool::new(false),
        unlocks: Mutex::new(HashMap::new()),
    });
    let started = start_master(host, &ssh, questions.clone()).await?;
    let typed_in_round = prompter.state.lock().ok().and_then(|state| state.typed.clone());
    let typed = request.typed.clone().or(typed_in_round);
    Some(match started {
        Ok(()) => attach(ssh, request.history.clone(), typed).await,
        Err(error) => Err(Failure {
            refused: login::refused(&error),
            by_source: login::by_source(&error),
            reason: login::describe(&error, &[]),
            declined: questions.declined.load(Ordering::Relaxed),
            sign_in: None,
            remote_login: false,
        }),
    })
}

/// The master, started with askpass pointed at `questions`. `None` when
/// askpass cannot be set up here: the login reports an error.
async fn start_master(
    host: &Host,
    ssh: &SshClient,
    questions: Arc<Questions>,
) -> Option<Result<(), CordisError>> {
    let registration = askpass(host, askpass_server::register(questions))?;
    let environment = askpass(host, registration.environment())?;
    ensure_ssh_folder();
    let idle = std::time::Duration::from_secs(plan::IDLE_SECONDS);
    let started = ssh
        .ensure_master(&environment, idle)
        .await
        .map_err(|error| CordisError::OpenSshLogin { cause: error.cause });
    // Askpass answers until the master is up, and no longer.
    drop(registration);
    Some(started)
}

/// What askpass gave, or `None` after saying why the built-in client logs in.
fn askpass<T>(host: &Host, result: Result<T, String>) -> Option<T> {
    result
        .map_err(|error| {
            eprintln!("cordis-desktop: {} OpenSSH askpass failed: {error}", host.label)
        })
        .ok()
}

/// `~/.ssh`, where this app's own sockets go: `ssh` makes no folder for one.
fn ensure_ssh_folder() {
    let Some(home) = cordis_desktop_core::home::reachable() else { return };
    let folder = home.join(".ssh");
    if folder.is_dir() {
        return;
    }
    if let Err(error) = std::fs::create_dir_all(&folder) {
        eprintln!("cordis-desktop: {}: {error}", folder.display());
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700));
    }
}

/// One login's questions, from `ssh` through askpass.
struct Questions {
    asker: Asker,
    prompter: Arc<Prompter>,
    /// Where the login goes, for the host-key question's title.
    place: (String, u16),
    declined: AtomicBool,
    /// How many times each key's passphrase was asked.
    unlocks: Mutex<HashMap<String, u32>>,
}

#[async_trait::async_trait]
impl Answers for Questions {
    async fn answer(&self, prompt: String, confirm: bool) -> Option<String> {
        let answer = if confirm {
            self.confirm(&prompt).await
        } else {
            match Question::of(&prompt) {
                Question::HostKey => self.trust(&prompt).await,
                Question::Passphrase { key } => self.unlock(&key).await,
                Question::Prompt { text } => {
                    let asked = Challenge {
                        name: String::new(),
                        instruction: String::new(),
                        prompts: vec![Prompt { text, echo: false }],
                    };
                    self.prompter
                        .answer(&asked)
                        .await
                        .and_then(|answers| answers.into_iter().next())
                }
            }
        };
        if answer.is_none() {
            self.declined.store(true, Ordering::Relaxed);
        }
        answer
    }
}

impl Questions {
    /// A key `ssh` has not seen for this host: the Trust question the
    /// built-in client asks, with what `ssh` printed for it.
    async fn trust(&self, prompt: &str) -> Option<String> {
        let (algorithm, fingerprint) = fingerprint_of(prompt);
        // A jump host's key is asked about too: name the one `ssh` names.
        let (host, port) = host_of(prompt).unwrap_or_else(|| self.place.clone());
        let question = login::trust(&host, port, &algorithm, &fingerprint);
        let reply = self.asker.ask(question).await?;
        // Another key than the one published: `ssh` is told no.
        (!login::published_differs(&reply, &fingerprint)).then(|| "yes".to_owned())
    }

    async fn unlock(&self, key: &str) -> Option<String> {
        let attempt = {
            let mut unlocks = self.unlocks.lock().ok()?;
            let attempt = unlocks.entry(key.to_owned()).or_insert(0);
            *attempt += 1;
            *attempt
        };
        let reply = self.asker.ask(login::passphrase(key, None, attempt)).await?;
        reply.values.into_iter().next()
    }

    async fn confirm(&self, prompt: &str) -> Option<String> {
        let question = cordis_desktop_core::dialog::Dialog::confirm(
            prompt.lines().next().unwrap_or("Allow?").trim(),
            None,
            "Allow",
            cordis_desktop_core::dialog::Role::Confirm,
            Vec::new(),
        );
        self.asker.ask(question).await.map(|_| String::new())
    }
}

/// The host `ssh` names in `The authenticity of host 'lab (10.0.0.4)'`,
/// or `'[lab]:2222 (…)'`, with its port.
fn host_of(prompt: &str) -> Option<(String, u16)> {
    let quoted = prompt.split_once("authenticity of host '")?.1.split_once('\'')?.0;
    let name = quoted.split(" (").next()?.trim();
    if let Some(bracketed) = name.strip_prefix('[') {
        let (host, port) = bracketed.split_once("]:")?;
        return Some((host.to_owned(), port.parse().ok()?));
    }
    (!name.is_empty()).then(|| (name.to_owned(), 22))
}

/// `ED25519 key fingerprint is: SHA256:…` from `ssh`'s notice, as the
/// algorithm and the fingerprint; the whole notice when it is not there.
fn fingerprint_of(prompt: &str) -> (String, String) {
    prompt
        .lines()
        .find_map(|line| {
            let (algorithm, fingerprint) = line.split_once("key fingerprint is")?;
            let fingerprint = fingerprint.trim_start_matches(':').trim().trim_end_matches('.');
            Some((algorithm.trim().to_owned(), fingerprint.to_owned()))
        })
        .unwrap_or_else(|| (String::new(), prompt.trim().to_owned()))
}

#[cfg(test)]
mod tests {
    use super::{fingerprint_of, host_of};

    #[test]
    fn the_host_asked_about_is_the_one_ssh_names() {
        let hop = "The authenticity of host 'gate.example.org (192.0.2.1)' can't be established.";
        assert_eq!(host_of(hop), Some(("gate.example.org".into(), 22)));
        let ported = "The authenticity of host '[10.0.0.4]:2222 ([10.0.0.4]:2222)' can't be";
        assert_eq!(host_of(ported), Some(("10.0.0.4".into(), 2222)));
        assert_eq!(host_of("Password:"), None);
    }

    #[test]
    fn the_fingerprint_is_read_from_ssh_s_notice() {
        let notice = "The authenticity of host '[10.0.0.4]:2222' can't be established.\n\
                      ED25519 key fingerprint is: SHA256:i5D8jGPL.\n\
                      Are you sure you want to continue connecting (yes/no/[fingerprint])? ";
        assert_eq!(fingerprint_of(notice), ("ED25519".into(), "SHA256:i5D8jGPL".into()));
        let older = "ECDSA key fingerprint is SHA256:abc.\nAre you sure (yes/no)? ";
        assert_eq!(fingerprint_of(older), ("ECDSA".into(), "SHA256:abc".into()));
    }
}
