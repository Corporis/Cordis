//! Logging in with the system's OpenSSH (`tether_desktop::openssh`).
//!
//! The login is `ssh`'s: it reads `~/.ssh/config`, offers the keys and the
//! agent `ssh` would, checks `~/.ssh/known_hosts`, and leaves a ControlMaster
//! behind it. Each tab after is a session on that master — and so is an
//! `ssh` typed in a terminal, when the configuration gives the host a
//! ControlPath. Every question `ssh` has comes here through `askpass` and is
//! answered as the built-in client answers one: the saved password, a code
//! from this device's seed, or a dialog.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tether_desktop::askpass::Question;
use tether_desktop::hosts::Host;
use tether_desktop::login;
use tether_desktop::openssh::{self as plan, Engine, Plan, Resolved};
use tether_ffi::{AuthPrompt, CancellationToken, EnvVar, InteractivePrompter, OpenSsh};

use super::{
    Asker, Dialled, Failure, Prompter, Rounds, code_source, saved_password, shell, ssh_target,
};
use crate::askpass_server::{self, Answers};
use crate::workspace::HistoryLaunch;

/// A dial through OpenSSH: a master already running for the host — this
/// app's, or one a terminal left — or, with OpenSSH chosen, a login that
/// leaves one. `None` is "not this way": the built-in client logs in.
pub(super) async fn dial(
    host: &Host,
    jumps: &[Host],
    typed: Option<String>,
    saved: bool,
    asker: &Asker,
    history: Option<HistoryLaunch>,
) -> Option<Result<Dialled, Failure>> {
    let planned = if plan::current() == Engine::OpenSsh { reach(host, jumps).await } else { None };
    let running =
        planned.clone().unwrap_or_else(|| OpenSsh { target: ssh_target(host), args: Vec::new() });
    if tether_ffi::openssh_master_running(running.clone()).await {
        return Some(attach(running, history, None).await);
    }
    login(host, planned?, typed, saved, asker, history).await
}

/// Whether a dial would log in through OpenSSH, which asks its own
/// questions: no password is asked for before it.
pub(crate) fn logs_in(host: &Host) -> bool {
    host.allows_master()
        && plan::current() == Engine::OpenSsh
        && plan::unsupported(host, &[]).is_none()
}

/// The command line that reaches `host` the way `ssh` typed in a terminal
/// would, or `None` when only the built-in client can.
async fn reach(host: &Host, jumps: &[Host]) -> Option<OpenSsh> {
    if let Some(why) = plan::unsupported(host, jumps) {
        eprintln!("tether-desktop: {} logs in with the built-in client: {why}", host.label);
        return None;
    }
    let mut hops = Vec::new();
    for jump in jumps {
        if fits(jump).await {
            hops.push(jump.label.trim().to_owned());
        } else if jump.key_path.is_some() {
            eprintln!(
                "tether-desktop: {} logs in with the built-in client: jump host {} has a key \
                 file the configuration does not name",
                host.label, jump.label
            );
            return None;
        } else {
            hops.push(plan::jump_spec(jump));
        }
    }
    let chosen =
        if fits(host).await { plan::aliased(host, &hops) } else { plan::explicit(host, &hops) };
    let resolved = resolve(&chosen).await?;
    let chosen = if resolved.control_path { chosen } else { plan::with_own_socket(chosen) };
    Some(OpenSsh { target: chosen.target, args: chosen.args })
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

async fn resolve(chosen: &Plan) -> Option<Resolved> {
    let ssh = OpenSsh { target: chosen.target.clone(), args: chosen.args.clone() };
    let config = tether_ffi::openssh_resolve(ssh).await?;
    Some(Resolved {
        hostname: config.hostname,
        user: config.user,
        port: config.port,
        control_path: config.control_path.is_some(),
    })
}

async fn attach(
    ssh: OpenSsh,
    history: Option<HistoryLaunch>,
    typed: Option<String>,
) -> Result<Dialled, Failure> {
    tether_ffi::connect_over_openssh_cancellable(
        ssh,
        shell(history, false),
        CancellationToken::new(),
    )
    .await
    .map(|session| Dialled { session, typed })
    .map_err(|error| Failure::connection(login::describe(&error, &[])))
}

/// `ssh -M` with this app answering its questions, then a tab on the
/// master it left. `None` when askpass cannot be set up here.
async fn login(
    host: &Host,
    ssh: OpenSsh,
    typed: Option<String>,
    saved: bool,
    asker: &Asker,
    history: Option<HistoryLaunch>,
) -> Option<Result<Dialled, Failure>> {
    let password = typed.clone().or_else(|| saved.then(|| saved_password(host)).flatten());
    let prompter = Arc::new(Prompter {
        asker: asker.clone(),
        password,
        code: code_source(host),
        verified: Arc::new(Mutex::new(None)),
        place: host.display_name(),
        state: Mutex::new(Rounds::default()),
    });
    let questions = Arc::new(Questions {
        asker: asker.clone(),
        prompter: prompter.clone(),
        place: (host.hostname.clone(), host.port),
        declined: AtomicBool::new(false),
        unlocks: Mutex::new(HashMap::new()),
    });
    let registration = match askpass_server::register(questions.clone()) {
        Ok(registration) => registration,
        Err(error) => {
            eprintln!("tether-desktop: {} logs in with the built-in client: {error}", host.label);
            return None;
        }
    };
    let environment = match registration.environment() {
        Ok(environment) => environment,
        Err(error) => {
            eprintln!("tether-desktop: {} logs in with the built-in client: {error}", host.label);
            return None;
        }
    };
    ensure_ssh_folder();
    let environment = environment.into_iter().map(|(key, value)| EnvVar { key, value }).collect();
    let started = tether_ffi::openssh_start_master(
        ssh.clone(),
        environment,
        plan::IDLE_SECONDS,
        CancellationToken::new(),
    )
    .await;
    drop(registration);
    let typed_in_round = prompter.state.lock().ok().and_then(|state| state.typed.clone());
    let typed = typed.or(typed_in_round);
    Some(match started {
        Ok(()) => attach(ssh, history, typed).await,
        Err(error) => Err(Failure {
            refused: login::refused(&error),
            reason: login::describe(&error, &[]),
            declined: questions.declined.load(Ordering::Relaxed),
            sign_in: None,
        }),
    })
}

/// `~/.ssh`, where this app's own sockets go: `ssh` makes no folder for one.
fn ensure_ssh_folder() {
    let Some(home) = dirs::home_dir() else { return };
    let folder = home.join(".ssh");
    if folder.is_dir() {
        return;
    }
    if let Err(error) = std::fs::create_dir_all(&folder) {
        eprintln!("tether-desktop: {}: {error}", folder.display());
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
                    let asked = vec![AuthPrompt { text, echo: false }];
                    self.prompter.answer(String::new(), asked).await.into_iter().next()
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
        self.asker.ask(question).await.map(|_| "yes".to_owned())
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
        let question = tether_desktop::dialog::Dialog::confirm(
            prompt.lines().next().unwrap_or("Allow?").trim(),
            None,
            "Allow",
            tether_desktop::dialog::Role::Confirm,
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
