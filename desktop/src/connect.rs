//! Dialling a host from the library: the Mac `SessionTab.dial` and
//! `AuthenticationCoordinator`.
//!
//! The credentials go in the Mac order — this device's key (from the
//! keychain, or key files), a password (typed, or saved and not refused),
//! then whatever the server asks — and every question a login has goes to
//! the window through [`Asker`], one at a time. A host key is checked
//! against the pins and `known_hosts` first ([`trust`]).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tether_core::ssh::{Endpoint, KeyUnlocker};
use tether_core::terminal::{Options, ScreenSize};
use tether_core::{Credential, Dial, Jump, Local, TerminalSession, TetherError};
use tether_desktop_core::hosts::{self, Confirmation, Host};
use tether_desktop_core::login;

use self::prompter::{Prompter, Rounds, Unlocker, code_source};
use self::route::route;
use self::trust::Trust;
use crate::platform::secrets;

mod asker;
mod launch;
pub(crate) mod openssh;
mod prompter;
mod refused;
mod route;
mod trust;

pub(crate) use self::asker::{Asker, Question};
pub(crate) use self::launch::Launch;
pub(crate) use self::refused::Refused;
pub(crate) use self::route::{route_label, tunnel_proxy};

/// What the far side is told it is talking to.
pub const TERM: &str = "xterm-256color";

/// What a shell is told beside `TERM`, here and on a host: the embedded
/// graphics backend, so that clients such as Codex enable Kitty graphics.
/// `TERM` still describes the text capabilities.
pub(crate) fn environment() -> Vec<(String, String)> {
    vec![("TERM_PROGRAM".into(), "tether-ghostty".into())]
}
pub const SCROLLBACK: usize = 10_000;

/// The size a shell starts at, before its pane is measured.
fn first_size() -> ScreenSize {
    ScreenSize::new(80, 24)
}

fn options() -> Options {
    Options { scrollback_lines: SCROLLBACK }
}

/// A live session, and the account password a person typed during the
/// login — what a keep-password question offers.
pub struct Dialled {
    pub session: Arc<TerminalSession>,
    pub typed: Option<String>,
    /// Which of the host's addresses was reached, when it lists several.
    pub node: Option<String>,
}

/// Why a dial failed, and whether it was the login that was refused.
pub struct Failure {
    pub reason: String,
    pub refused: bool,
    pub declined: bool,
    /// The tunnel hostname whose Access asks for a sign-in first: what a
    /// Sign In opens the browser at (Decisions/0026).
    pub sign_in: Option<String>,
    /// The server may have refused by where the connection comes from:
    /// Could Not Connect offers to look up this device's address.
    pub by_source: bool,
}

impl Failure {
    pub fn connection(reason: String) -> Self {
        Self { reason, refused: false, declined: false, sign_in: None, by_source: false }
    }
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
    read_password(host).ok().flatten()
}

/// `saved_password`, telling a keychain that could not be read from one
/// that holds nothing: an editor must not take the first for the second.
pub fn read_password(host: &Host) -> Result<Option<String>, String> {
    Ok(secrets::read(secrets::PASSWORDS, &host.password_id)?.filter(|p| !p.is_empty()))
}

/// Whether something other than a typed password can log in: a key in the
/// keychain, a key file, or a saved password not refused (`passwordSource`).
pub(crate) fn can_log_in(host: &Host, refused: &Refused) -> bool {
    host.key_secret.is_some()
        || !key_files(host).is_empty()
        || refused.saved_password(host).is_some()
}

/// The person's login shell on this machine, where its tab's history left
/// it, writing on to that history.
pub(crate) fn shell(launch: Option<Launch>) -> Local {
    let directory = launch.as_ref().and_then(|launch| launch.directory.clone()).filter(|path| {
        let path = std::path::Path::new(path);
        path.is_absolute() && path.is_dir()
    });
    // In the person's home otherwise, whatever directory an app launched
    // from Finder or the Dock inherited.
    let directory =
        directory.or_else(|| std::env::var("HOME").ok().filter(|path| path.starts_with('/')));
    let command = environment()
        .into_iter()
        .fold(tether_core::local_shell::Command::login_shell(), |shell, (key, value)| {
            shell.env(key, value)
        });
    let local = Local::running(command)
        .term(TERM)
        .size(first_size())
        .options(options())
        .history(launch.and_then(Launch::archive));
    match directory {
        Some(directory) => local.directory(directory),
        None => local,
    }
}

/// Opens [`shell`]: the session, or what the system said.
pub(crate) async fn open_shell(
    launch: Option<Launch>,
) -> Result<Arc<TerminalSession>, TetherError> {
    Ok(Arc::new(shell(launch).open().await?))
}

/// One login: the host, the hosts it is reached through (first to last,
/// [`Host::chain`]), a password a person just typed, where its questions
/// go, the history its shell writes, and the saved passwords refused so far.
pub(crate) struct Login {
    pub host: Host,
    pub jumps: Vec<Host>,
    pub typed: Option<String>,
    pub asker: Asker,
    pub history: Option<Launch>,
    pub refused: Refused,
}

/// Logs in and opens a shell. Without a typed password the saved one is
/// offered, unless the host refused it this run.
///
/// A host listing several addresses ([`Host::addresses`]) is tried at each
/// in turn until one is reached; a refused or declined login stops there,
/// since the next node would ask the same.
pub(crate) async fn dial(login: Login) -> Result<Dialled, Failure> {
    let addresses = login.host.addresses();
    if addresses.len() <= 1 {
        return dial_at(login).await;
    }
    let mut last = None;
    for address in &addresses {
        let at = Login {
            host: login.host.at(address),
            jumps: login.jumps.clone(),
            typed: login.typed.clone(),
            asker: login.asker.clone(),
            history: login.history.clone(),
            refused: login.refused.clone(),
        };
        match dial_at(at).await {
            Ok(dialled) => return Ok(Dialled { node: Some(address.clone()), ..dialled }),
            Err(failure) if failure.refused || failure.declined || failure.sign_in.is_some() => {
                return Err(failure);
            }
            Err(failure) => last = Some(failure),
        }
    }
    Err(last.unwrap_or_else(|| Failure::connection("No address to reach.".into())))
}

async fn dial_at(login: Login) -> Result<Dialled, Failure> {
    if let Some(problem) = login.host.route_problem() {
        return Err(Failure::connection(problem));
    }
    if openssh::logs_in(&login.host) {
        return openssh::dial(&login).await;
    }
    built_in(login).await
}

/// What the built-in client offers and checks, and what it learns while
/// it does: kept apart so the outcome can be read once the login is over.
struct Offer {
    secrets: Vec<Credential>,
    keys: Vec<String>,
    unread: Option<String>,
    prompter: Arc<Prompter>,
    trust: Arc<Trust>,
    through: Vec<Jump>,
}

/// The login through the SDK's own client.
async fn built_in(login: Login) -> Result<Dialled, Failure> {
    let mut offer = offer(&login);
    let (secrets, through) =
        (std::mem::take(&mut offer.secrets), std::mem::take(&mut offer.through));
    let host = &login.host;
    let history = login.history.clone().and_then(Launch::archive);
    let dialled = match route(host, through) {
        Ok(selected) => {
            Dial::new(Endpoint::new(host.ssh_hostname().to_owned(), host.port), &host.username)
                .verifier(offer.trust.clone())
                .route(selected)
                .term(TERM)
                .environment(environment())
                .size(first_size())
                .options(options())
                .history(history)
                .connect(secrets)
                .await
                .map_err(TetherError::from)
        }
        Err(error) => Err(error),
    };
    let typed_in_round = offer.prompter.state.lock().ok().and_then(|state| state.typed.clone());
    match dialled {
        Ok(session) => Ok(Dialled {
            session: Arc::new(session),
            typed: login.typed.or(typed_in_round),
            node: None,
        }),
        Err(error) => Err(failure(host, error, &offer)),
    }
}

/// The keys, the password and the questions offered to `login`'s host,
/// and the trust its host key is checked with.
fn offer(login: &Login) -> Offer {
    let host = &login.host;
    let Keys { names, offered: mut secrets, unread } = keys(host, &login.asker);
    let password = login.typed.clone().or_else(|| login.refused.saved_password(host));
    // After the keys, so a key that works is used first.
    if let Some(password) = password.clone() {
        secrets.push(Credential::Password(password));
    }
    // The key most recently trusted: each hop's in its turn, then the
    // destination's — what an MFA Device is asked about for that login.
    let verified = Arc::new(Mutex::new(None));
    let prompter = Arc::new(Prompter {
        asker: login.asker.clone(),
        password,
        code: code_source(host),
        verified: verified.clone(),
        place: host.display_name(),
        state: Mutex::new(Rounds::default()),
    });
    secrets.push(Credential::Interactive(prompter.clone()));
    let through =
        login.jumps.iter().map(|jump| hop(jump, &login.asker, &login.refused, &verified)).collect();
    let confirm = (host.confirmation != Confirmation::Automatic)
        .then(|| (host.display_name(), host.address()));
    let trust = Arc::new(Trust {
        asker: login.asker.clone(),
        refusal: Mutex::new(None),
        declined: AtomicBool::new(false),
        destination: (host.ssh_hostname().to_owned(), host.port),
        confirm,
        verified,
    });
    Offer { secrets, keys: names, unread, prompter, trust, through }
}

/// Why `host`'s login failed, in the words a person is shown.
fn failure(host: &Host, error: TetherError, offer: &Offer) -> Failure {
    let refusal = offer.trust.refusal.lock().ok().and_then(|reason| reason.clone());
    let reason = refusal.unwrap_or_else(|| login::describe(&error, &offer.keys));
    let reason = match &offer.unread {
        Some(unread) => format!("{reason} {unread}"),
        None => reason,
    };
    Failure {
        refused: login::refused(&error),
        by_source: login::by_source(&error),
        sign_in: matches!(error, TetherError::SignInRequired { .. })
            .then(|| host.tunnel.clone())
            .flatten(),
        reason,
        declined: offer.trust.declined.load(Ordering::Relaxed),
    }
}

/// A jump host's login: its own keys, its own saved password and code,
/// and its own questions, named by the hop so a person knows which machine
/// asks. Nothing given for the destination is offered to it (Decisions/0019).
fn hop(
    jump: &Host,
    asker: &Asker,
    refused: &Refused,
    verified: &Arc<Mutex<Option<String>>>,
) -> Jump {
    let Keys { mut offered, .. } = keys(jump, asker);
    let password = refused.saved_password(jump);
    if let Some(password) = password.clone() {
        offered.push(Credential::Password(password));
    }
    let prompter = Arc::new(Prompter {
        asker: asker.clone(),
        password,
        code: code_source(jump),
        verified: verified.clone(),
        place: jump.address(),
        state: Mutex::new(Rounds::default()),
    });
    offered.push(Credential::Interactive(prompter));
    Jump {
        endpoint: Endpoint::new(jump.hostname.clone(), jump.port),
        user: jump.username.clone(),
        credentials: offered,
    }
}

/// The private keys a login offers, by name, and why this device's key
/// could not be offered when the keychain would not give it.
struct Keys {
    names: Vec<String>,
    offered: Vec<Credential>,
    unread: Option<String>,
}

fn keys(host: &Host, asker: &Asker) -> Keys {
    let mut unread = None;
    // This device's key, whatever the other devices use: offered alone.
    let found: Vec<(String, String)> = match &host.key_secret {
        Some(secret) => match secrets::read(secrets::CREDENTIALS, secret) {
            Ok(pem) => pem.map(|pem| (pem, format!("{} key", host.label))).into_iter().collect(),
            Err(error) => {
                // The keychain's reason names the item, never what it holds.
                eprintln!("tether-desktop: keychain: {error}");
                let label = &host.label;
                unread =
                    Some(format!("The {label} key could not be read from the keychain: {error}"));
                Vec::new()
            }
        },
        None => key_files(host)
            .into_iter()
            .filter_map(|(name, path)| Some((std::fs::read_to_string(&path).ok()?, name)))
            .collect(),
    };
    let offered = found
        .iter()
        .map(|(pem, name)| {
            let unlock: Arc<dyn KeyUnlocker> =
                Arc::new(Unlocker { asker: asker.clone(), name: name.clone() });
            Credential::PrivateKey { pem: pem.clone(), passphrase: None, unlock: Some(unlock) }
        })
        .collect();
    let names = found.into_iter().map(|(_, name)| name).collect();
    Keys { names, offered, unread }
}

/// Another terminal on a host already logged in to: a second channel on its
/// lease (`TabSet.open(host, on:)`).
pub(crate) async fn on_lease(
    connection: tether_core::Connection,
    launch: Option<Launch>,
) -> Result<Arc<TerminalSession>, String> {
    let history = launch.and_then(Launch::archive);
    connection
        .shell_recorded(TERM, &environment(), first_size(), options(), history)
        .await
        .map(Arc::new)
        .map_err(|error| error.to_string())
}
