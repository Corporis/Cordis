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

use cordis_core::ssh::{Endpoint, KeyUnlocker};
use cordis_core::terminal::{Options, ScreenSize};
use cordis_core::tunnel::Transport;
use cordis_core::{CordisError, Credential, Dial, Jump, Local, Route, TerminalSession};
use cordis_desktop_core::hosts::{self, Confirmation, ConnectionMethod, Host};
use cordis_desktop_core::library::authorization;
use cordis_desktop_core::login;

use self::prompter::{Prompter, Rounds, Unlocker, code_source};
use self::route::route;
use self::trust::Trust;
use crate::platform::secrets;

mod asker;
mod launch;
#[cfg(unix)]
mod openssh;
mod prompter;
mod refused;
mod route;
#[cfg(target_os = "macos")]
pub(crate) mod terminal_fill;
mod trust;

pub(crate) use self::asker::{Asker, Question};
pub(crate) use self::launch::Launch;
pub(crate) use self::refused::Refused;
pub(crate) use self::route::{route_label, tunnel_proxy};

/// What the far side is told it is talking to.
pub const TERM: &str = "xterm-256color";

/// What a shell is told beside `TERM`, here and on a host: the embedded
/// graphics backend, so that clients such as Codex enable Kitty graphics,
/// and the person's language as a UTF-8 locale
/// (`cordis_desktop_core::locale`). `TERM` still describes the text
/// capabilities. A remote shell's launch adds its marker
/// (`cordis_desktop_core::shell_tty::MARKER`), and one on a continued Mac the
/// terminal it wants (`cordis_desktop_core::handoff::TERMINAL`).
pub(crate) fn environment(launch: Option<&Launch>) -> Vec<(String, String)> {
    let mut environment = vec![
        ("TERM_PROGRAM".into(), "cordis-ghostty".into()),
        ("COLORTERM".into(), "truecolor".into()),
    ];
    if let Some(lang) = cordis_desktop_core::locale::lang() {
        environment.push(("LANG".into(), lang));
    }
    if let Some(marker) = launch.and_then(|launch| launch.marker.clone()) {
        environment.push((cordis_desktop_core::shell_tty::MARKER.into(), marker));
    }
    if let Some(terminal) = launch.and_then(|launch| launch.showing.clone()) {
        environment.push((cordis_desktop_core::handoff::TERMINAL.into(), terminal));
    }
    environment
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
    /// The machine behind that name the socket reached: a [`Pin`].
    pub pin: Option<Pin>,
}

/// A name and the address it led to last time. Behind a round-robin name
/// (`lumi.csc.fi`) each lookup may lead to another login node, and the
/// tmux a terminal left is on the one it was on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pin {
    pub name: String,
    pub address: std::net::IpAddr,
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
    /// This Mac's Remote Login is off: guided to turn it on rather than
    /// told the login failed (`crate::remote_login`).
    pub remote_login: bool,
}

impl Failure {
    pub fn connection(reason: String) -> Self {
        Self {
            reason,
            refused: false,
            declined: false,
            sign_in: None,
            by_source: false,
            remote_login: false,
        }
    }

    /// Nothing answered there: another address, or a tunnel, may. A login
    /// refused or declined, or a sign-in asked for, would be the same
    /// anywhere.
    fn reachable_elsewhere(&self) -> bool {
        !(self.refused || self.declined || self.sign_in.is_some() || self.remote_login)
    }
}

/// This device's Secure Enclave key, when `host` lets it in: one of its
/// authorizations is for this key (Decisions/0035).
pub(crate) fn device_key(host: &Host) -> Option<Arc<dyn cordis_core::ssh::DeviceKey>> {
    let key = crate::platform::device_key::existing()?;
    let material = authorization::key_material(&key.public_key()).ok()?;
    host.device_keys.contains(&material).then_some(key)
}

/// Where OpenSSH looks for a key's certificate: beside it, `-cert.pub`
/// after its name (Decisions/0036).
pub fn certificate_path(key: &std::path::Path) -> PathBuf {
    let mut name = key.as_os_str().to_owned();
    name.push("-cert.pub");
    PathBuf::from(name)
}

/// The certificate beside a key file, unless it has run out: an expired
/// one is not offered, and the key goes bare.
pub(crate) fn current_certificate(key: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(certificate_path(key)).ok()?;
    let expired = cordis_core::ssh::read_certificate(&text)
        .is_ok_and(|info| info.expired_at(std::time::SystemTime::now()));
    (!expired).then_some(text)
}

/// The host's own key file's certificate, when it has run out: why the
/// login is not tried, naming the key and when. The server would refuse
/// it anyway, less clearly. Only for a key the host names: of the default
/// keys, another may still do.
pub fn expired_certificate(host: &Host) -> Option<String> {
    host.key_path.as_ref()?;
    let now = std::time::SystemTime::now();
    key_files(host).into_iter().find_map(|(name, path)| {
        let text = std::fs::read_to_string(certificate_path(&path)).ok()?;
        let info = cordis_core::ssh::read_certificate(&text).ok()?;
        let until = info.valid_before.filter(|_| info.expired_at(now))?;
        let when = cordis_desktop_core::config_import::when(until);
        Some(format!("The certificate for {name} expired on {when}."))
    })
}

/// The key files offered, by name: the bound `IdentityFile`, or the default
/// identities for a host that logs in as `ssh` does.
pub fn key_files(host: &Host) -> Vec<(String, PathBuf)> {
    let Some(home) = cordis_desktop_core::home::folder() else { return Vec::new() };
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

pub(crate) fn uses_openssh(_host: &Host) -> bool {
    #[cfg(unix)]
    return openssh::logs_in(_host);
    #[cfg(not(unix))]
    false
}

/// The person's login shell on this machine, where its tab's history left
/// it, writing on to that history.
pub(crate) fn shell(launch: Option<Launch>) -> Local {
    let directory = launch.as_ref().and_then(|launch| launch.directory.clone()).filter(|path| {
        let path = std::path::Path::new(path);
        path.is_absolute() && path.is_dir()
    });
    // In the person's home otherwise, regardless of how the app was launched.
    #[cfg(windows)]
    let directory = directory.map(PathBuf::from).or_else(dirs::home_dir);
    #[cfg(not(windows))]
    let directory =
        directory.or_else(|| std::env::var("HOME").ok().filter(|path| path.starts_with('/')));
    let shell = match launch.as_ref().and_then(|launch| launch.command.as_deref()) {
        Some(command) => cordis_core::local_shell::Command::through_shell(command),
        #[cfg(windows)]
        None => cordis_desktop_core::quick::Preferences::load().local_shell.command(),
        #[cfg(not(windows))]
        None => cordis_core::local_shell::Command::login_shell(),
    };
    let told = environment(None);
    #[cfg(target_os = "macos")]
    let told = told.into_iter().chain(terminal_fill::environment());
    let command = told.into_iter().fold(shell, |shell, (key, value)| shell.env(key, value));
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
) -> Result<Arc<TerminalSession>, CordisError> {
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
    /// Where the terminal reached its host last time, dialled first.
    pub pin: Option<Pin>,
}

impl Login {
    /// The same login, to `host`: one of its addresses, or its tunnel.
    fn clone_for(&self, host: Host) -> Login {
        Login {
            host,
            jumps: self.jumps.clone(),
            typed: self.typed.clone(),
            asker: self.asker.clone(),
            history: self.history.clone(),
            refused: self.refused.clone(),
            pin: self.pin.clone(),
        }
    }

    /// The address to dial for this login's host: [`pinned`].
    fn pinned(&self) -> Option<std::net::IpAddr> {
        pinned(&self.host, self.pin.as_ref())
    }
}

/// The address `pin` holds, when `host` is reached directly at the name it
/// was made for. A jump or a tunnel reaches the name elsewhere, and a host
/// whose address was edited is another name.
fn pinned(host: &Host, pin: Option<&Pin>) -> Option<std::net::IpAddr> {
    let pin = pin?;
    let direct = host.method == Some(ConnectionMethod::Direct);
    (direct && pin.name == host.ssh_hostname()).then_some(pin.address)
}

/// Logs in and opens a shell. Without a typed password the saved one is
/// offered, unless the host refused it this run.
///
/// A host listing several addresses ([`Host::addresses`]) is tried at each
/// in turn until one is reached; a refused or declined login stops there,
/// since the next node would ask the same. A direct host that also names a
/// tunnel goes through it when no address answers, verified as the host it
/// is (Decisions/0034).
pub(crate) async fn dial(login: Login) -> Result<Dialled, Failure> {
    #[cfg(target_os = "macos")]
    if login.host.is_this_mac() && !crate::remote_login::on().await {
        return Err(Failure {
            remote_login: true,
            ..Failure::connection("Remote Login is off.".into())
        });
    }
    let fallback = login.host.tunnel_fallback();
    let tried = dial_addresses(login.clone_for(login.host.clone())).await;
    match (tried, fallback) {
        (Err(failure), Some(tunnel)) if failure.reachable_elsewhere() => {
            dial_at(login.clone_for(tunnel)).await
        }
        (tried, _) => tried,
    }
}

async fn dial_addresses(login: Login) -> Result<Dialled, Failure> {
    let addresses = login.host.addresses();
    if addresses.len() <= 1 {
        return dial_pinned(login).await;
    }
    let mut last = None;
    for address in &addresses {
        match dial_pinned(login.clone_for(login.host.at(address))).await {
            Ok(dialled) => return Ok(Dialled { node: Some(address.clone()), ..dialled }),
            Err(failure) if !failure.reachable_elsewhere() => return Err(failure),
            Err(failure) => last = Some(failure),
        }
    }
    Err(last.unwrap_or_else(|| Failure::connection("No address to reach.".into())))
}

/// The machine the name reached last time, when there was one; the name
/// itself when that machine does not answer, or there was none.
async fn dial_pinned(login: Login) -> Result<Dialled, Failure> {
    if login.pinned().is_some() {
        match dial_at(login.clone_for(login.host.clone())).await {
            Err(failure) if failure.reachable_elsewhere() => {}
            dialled => return dialled,
        }
    }
    dial_at(Login { pin: None, ..login }).await
}

async fn dial_at(login: Login) -> Result<Dialled, Failure> {
    if let Some(problem) = login.host.route_problem() {
        return Err(Failure::connection(problem));
    }
    if let Some(expired) = expired_certificate(&login.host) {
        return Err(Failure::connection(expired));
    }
    #[cfg(unix)]
    if uses_openssh(&login.host) {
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
    let command = login.history.as_ref().and_then(|launch| launch.command.clone());
    let history = login.history.clone().and_then(Launch::archive);
    let pinned =
        login.pinned().map(|address| Route::over(Transport::tcp(address.to_string(), host.port)));
    let dialled = match pinned.map_or_else(|| route(host, through), Ok) {
        Ok(selected) => {
            Dial::new(Endpoint::new(host.ssh_hostname().to_owned(), host.port), &host.username)
                .verifier(offer.trust.clone())
                .route(selected)
                .term(TERM)
                .environment(environment(login.history.as_ref()))
                .size(first_size())
                .options(options())
                .history(history)
                .command(command)
                .connect(secrets)
                .await
                .map_err(CordisError::from)
        }
        Err(error) => Err(error),
    };
    let typed_in_round = offer.prompter.state.lock().ok().and_then(|state| state.typed.clone());
    match dialled {
        Ok(session) => {
            let pin = session
                .connection()
                .and_then(|lease| lease.address())
                .map(|address| Pin { name: host.ssh_hostname().to_owned(), address });
            Ok(Dialled {
                session: Arc::new(session),
                typed: login.typed.or(typed_in_round),
                node: None,
                pin,
            })
        }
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
        account: host.is_this_mac().then(|| login::this_mac_password(&host.username)),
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
fn failure(host: &Host, error: CordisError, offer: &Offer) -> Failure {
    let refusal = offer.trust.refusal.lock().ok().and_then(|reason| reason.clone());
    let reason = refusal.unwrap_or_else(|| login::describe(&error, &offer.keys));
    let reason = match &offer.unread {
        Some(unread) => format!("{reason} {unread}"),
        None => reason,
    };
    Failure {
        refused: login::refused(&error),
        by_source: login::by_source(&error),
        sign_in: matches!(error, CordisError::SignInRequired { .. })
            .then(|| host.tunnel.clone())
            .flatten(),
        reason,
        declined: offer.trust.declined.load(Ordering::Relaxed),
        remote_login: false,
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
        account: None,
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
    let found: Vec<(String, String, Option<String>)> = match &host.key_secret {
        Some(secret) => match secrets::read(secrets::CREDENTIALS, secret) {
            Ok(pem) => {
                pem.map(|pem| (pem, format!("{} key", host.label), None)).into_iter().collect()
            }
            Err(error) => {
                // The keychain's reason names the item, never what it holds.
                eprintln!("cordis-desktop: keychain: {error}");
                let label = &host.label;
                unread =
                    Some(format!("The {label} key could not be read from the keychain: {error}"));
                Vec::new()
            }
        },
        None => key_files(host)
            .into_iter()
            .filter_map(|(name, path)| {
                let certificate = current_certificate(&path);
                Some((std::fs::read_to_string(&path).ok()?, name, certificate))
            })
            .collect(),
    };
    // This device's own key first, when the host lets it in: it never
    // leaves the device, so nothing else here could stand in for it.
    let held = device_key(host);
    let offered = held
        .iter()
        .map(|key| Credential::DeviceKey(Arc::clone(key)))
        .chain(found.iter().map(|(pem, name, certificate)| {
            let unlock: Arc<dyn KeyUnlocker> =
                Arc::new(Unlocker { asker: asker.clone(), name: name.clone() });
            Credential::PrivateKey {
                pem: pem.clone(),
                passphrase: None,
                unlock: Some(unlock),
                certificate: certificate.clone(),
            }
        }))
        .collect();
    let names = held
        .map(|_| "this device's key".to_owned())
        .into_iter()
        .chain(found.into_iter().map(|(_, name, _)| name))
        .collect();
    Keys { names, offered, unread }
}

/// Another terminal on a host already logged in to: a second channel on its
/// lease (`TabSet.open(host, on:)`).
pub(crate) async fn on_lease(
    connection: cordis_core::Connection,
    launch: Option<Launch>,
) -> Result<Arc<TerminalSession>, String> {
    let command = launch.as_ref().and_then(|launch| launch.command.clone());
    let environment = environment(launch.as_ref());
    let history = launch.and_then(Launch::archive);
    connection
        .shell_recorded(TERM, &environment, first_size(), options(), history, command.as_deref())
        .await
        .map(Arc::new)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod pin_tests {
    use super::*;

    #[test]
    fn a_pin_holds_only_for_the_name_it_was_made_for_reached_directly() {
        let address: std::net::IpAddr = "193.167.209.166".parse().unwrap();
        let pin = Pin { name: "lumi.csc.fi".into(), address };
        let host = Host {
            hostname: "lumi.csc.fi".into(),
            method: Some(ConnectionMethod::Direct),
            ..Host::local()
        };
        assert_eq!(pinned(&host, Some(&pin)), Some(address));
        assert_eq!(pinned(&host, None), None);
        let edited = Host { hostname: "lumi2.csc.fi".into(), ..host.clone() };
        assert_eq!(pinned(&edited, Some(&pin)), None, "another name");
        let jumped = Host { method: Some(ConnectionMethod::JumpHosts), ..host.clone() };
        assert_eq!(pinned(&jumped, Some(&pin)), None, "the jump looks the name up");
        // One node of several: the pin is that node's alone.
        let nodes = Host { hostname: "lumi.csc.fi, uan02.lumi".into(), ..host };
        assert_eq!(pinned(&nodes.at("lumi.csc.fi"), Some(&pin)), Some(address));
        assert_eq!(pinned(&nodes.at("uan02.lumi"), Some(&pin)), None);
    }
}

#[cfg(test)]
mod environment_tests {
    use std::sync::{Arc, Mutex};

    use cordis_desktop_core::shell_tty::{MARKER, new_marker};

    use super::*;

    /// A remote shell is started with its own marker, by which its tty is
    /// found; a shell here, which names its own pty, with none.
    #[test]
    fn a_remote_shell_carries_its_own_marker() {
        let marker = new_marker();
        let launch =
            Launch::new(None, None, None, Arc::new(Mutex::new(None))).marked(marker.clone());
        let marked = environment(Some(&launch));
        assert!(marked.contains(&(MARKER.to_owned(), marker)), "{marked:?}");
        assert!(!environment(None).iter().any(|(name, _)| name == MARKER));
    }

    #[test]
    fn only_a_shell_that_wants_one_terminal_names_it() {
        use cordis_desktop_core::handoff::TERMINAL;
        let launch = Launch::new(None, None, None, Arc::new(Mutex::new(None)));
        assert!(!environment(Some(&launch)).iter().any(|(name, _)| name == TERMINAL));
        let asked = environment(Some(&launch.showing(Some("{}".into()))));
        assert!(asked.contains(&(TERMINAL.to_owned(), "{}".to_owned())), "{asked:?}");
    }
}
