//! Dialling a host from the library: the Mac `SessionTab.dial` and
//! `AuthenticationCoordinator`.
//!
//! The credentials go in the Mac order — this device's key (from the
//! keychain, or key files), a password (typed, or saved), then whatever the
//! server asks — and every question a login has goes to the window through
//! [`Asker`], one at a time. A host key is checked against the pins and
//! `known_hosts` first; a new one is asked about, a changed one refused.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tether_desktop::dialog::{Dialog, Reply};
use tether_desktop::hosts::{self, Confirmation, Host};
use tether_desktop::known_hosts::{self, Verdict};
use tether_desktop::login::{self, Prompt};
use tether_desktop::split::PaneId;
use tether_desktop::totp::Totp;
use tether_ffi::{
    AuthPrompt, CancellationToken, Destination, HostIdentity, HostTrust, InteractivePrompter,
    LocalShell, LockedKey, PassphrasePrompter, Route, Secret, Session,
};
use tokio::sync::{mpsc, oneshot};

use crate::platform::{self, CodeProblem, DeviceCode, secrets};
use crate::workspace::HistoryLaunch;

pub(crate) mod openssh;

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
    /// Told when the question goes up: its time to answer starts then.
    pub shown: oneshot::Sender<()>,
}

/// Puts a login's questions to the window, from any thread.
#[derive(Clone)]
pub struct Asker {
    pub pane: Option<PaneId>,
    pub questions: mpsc::UnboundedSender<Question>,
    pub runtime: tokio::runtime::Handle,
}

impl Asker {
    /// The reply, or `None` when the person declined, the window went away,
    /// or nobody answered in time.
    pub async fn ask(&self, dialog: Dialog) -> Option<Reply> {
        self.ask_within(dialog, ANSWER).await
    }

    /// Questions go up one at a time, so `limit` runs from when this one is
    /// shown: one still waiting behind another cannot run out unseen.
    async fn ask_within(&self, dialog: Dialog, limit: Duration) -> Option<Reply> {
        let (answer, reply) = oneshot::channel();
        let (shown, presented) = oneshot::channel();
        let affirm = dialog.clone();
        self.questions.send(Question { pane: self.pane, dialog, answer, shown }).ok()?;
        // Dropped unshown: its terminal went, or the window did.
        presented.await.ok()?;
        // A GPUI task can ask too. Bind the timer to the session runtime
        // before awaiting it on the caller's executor.
        let timed = {
            let _runtime = self.runtime.enter();
            tokio::time::timeout(limit, reply)
        };
        let reply = timed.await.ok()?.ok()??;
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
    pub declined: bool,
    /// The tunnel hostname whose Access asks for a sign-in first: what a
    /// Sign In opens the browser at (Decisions/0026).
    pub sign_in: Option<String>,
}

impl Failure {
    pub fn connection(reason: String) -> Self {
        Self { reason, refused: false, declined: false, sign_in: None }
    }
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
    read_password(host).ok().flatten()
}

/// `saved_password`, telling a keychain that could not be read from one
/// that holds nothing: an editor must not take the first for the second.
pub fn read_password(host: &Host) -> Result<Option<String>, String> {
    Ok(secrets::read(secrets::PASSWORDS, &host.password_id)?.filter(|p| !p.is_empty()))
}

/// Whether something other than a typed password can log in: a key in the
/// keychain, a key file, or a saved password (`passwordSource`).
pub fn can_log_in(host: &Host) -> bool {
    host.key_secret.is_some() || !key_files(host).is_empty() || saved_password(host).is_some()
}

pub(crate) fn shell(launch: Option<HistoryLaunch>, local: bool) -> LocalShell {
    let directory = launch.as_ref().and_then(|launch| launch.directory.clone()).filter(|path| {
        let path = std::path::Path::new(path);
        local && path.is_absolute() && path.is_dir()
    });
    LocalShell {
        directory,
        term: TERM.into(),
        columns: 80,
        rows: 24,
        scrollback_lines: SCROLLBACK,
        shell: None,
        history: launch.and_then(HistoryLaunch::archive),
    }
}

/// A running ControlMaster for this host is a login already spent.
pub async fn master_running(host: &Host) -> bool {
    tether_ffi::ssh_master_running(ssh_target(host)).await
}

/// Logs in and opens a shell. `typed` is a password a person just gave;
/// without one, a saved password is offered unless `saved` is false — a
/// retry after a refusal asks instead. `jumps` are the library hosts the
/// host is reached through, first to last ([`Host::chain`]).
///
/// A live ControlMaster is looked for on every dial, not once per window:
/// a reconnect, a split or a retry finds the master a terminal started
/// since, and a master that ended since is not handed the login.
pub async fn dial(
    host: Host,
    jumps: Vec<Host>,
    typed: Option<String>,
    saved: bool,
    asker: Asker,
    history: Option<HistoryLaunch>,
) -> Result<Dialled, Failure> {
    if let Some(problem) = host.route_problem() {
        return Err(Failure::connection(problem));
    }
    let fail = |error: tether_ffi::TetherError, keys: &[String], refusal: Option<String>| Failure {
        refused: login::refused(&error),
        sign_in: matches!(error, tether_ffi::TetherError::SignInRequired { .. })
            .then(|| host.tunnel.clone())
            .flatten(),
        reason: refusal.unwrap_or_else(|| login::describe(&error, keys)),
        declined: false,
    };
    if host.allows_master()
        && let Some(dialled) =
            openssh::dial(&host, &jumps, typed.clone(), saved, &asker, history.clone()).await
    {
        return dialled;
    }
    let Keys { names, mut offered, unread } = keys(&host, &asker);
    let password = typed.clone().or_else(|| saved.then(|| saved_password(&host)).flatten());
    // After the keys, so a key that works is used first.
    if let Some(password) = password.clone() {
        offered.push(Secret::Password { password });
    }
    // The key most recently trusted: each hop's in its turn, then the
    // destination's — what an MFA Device is asked about for that login.
    let verified = Arc::new(Mutex::new(None));
    let prompter = Arc::new(Prompter {
        asker: asker.clone(),
        password,
        code: code_source(&host),
        verified: verified.clone(),
        via: None,
        state: Mutex::new(Rounds::default()),
    });
    offered.push(Secret::Interactive { prompter: prompter.clone() });
    let through = jumps.iter().map(|jump| hop(jump, &asker, &verified)).collect();
    let refusal = Arc::new(Mutex::new(None));
    let declined = Arc::new(AtomicBool::new(false));
    let confirm = (host.confirmation != Confirmation::Automatic)
        .then(|| (host.display_name(), host.address()));
    let trust = Arc::new(Trust {
        asker,
        refusal: refusal.clone(),
        declined: declined.clone(),
        destination: (host.hostname.clone(), host.port),
        confirm,
        verified,
    });
    let destination = Destination {
        host: host.hostname.clone(),
        port: host.port,
        user: host.username.clone(),
        term: TERM.into(),
        columns: 80,
        rows: 24,
        scrollback_lines: SCROLLBACK,
        history: history.and_then(HistoryLaunch::archive),
    };
    let dialled = tether_ffi::connect_routes_cancellable(
        destination,
        trust,
        offered,
        routes(
            through,
            host.tunnel.as_deref(),
            host.tunnel.as_deref().and_then(tunnel_proxy),
            access_headers(&host),
        ),
        CancellationToken::new(),
    )
    .await;
    let typed_in_round = prompter.state.lock().ok().and_then(|state| state.typed.clone());
    dialled.map(|session| Dialled { session, typed: typed.or(typed_in_round) }).map_err(|error| {
        let refusal = refusal.lock().ok().and_then(|reason| reason.clone());
        let failure = fail(error, &names, refusal);
        let reason = match unread {
            Some(unread) => format!("{} {unread}", failure.reason),
            None => failure.reason,
        };
        Failure { declined: declined.load(Ordering::Relaxed), reason, ..failure }
    })
}

/// The ways to a host, in order: its address — through its jump hosts when
/// it has them — then its tunnel, which is tried only when that does not
/// reach it (Decisions/0024). `proxy` is the tunnel's alone: an address
/// goes where `ssh` would send it, and `ssh` reads no proxy settings.
fn routes(
    through: Vec<tether_ffi::Jump>,
    tunnel: Option<&str>,
    proxy: Option<String>,
    headers: Vec<(String, String)>,
) -> Vec<Route> {
    let first = if through.is_empty() {
        Route::Direct { proxy: None }
    } else {
        Route::Jumps { jumps: through }
    };
    let tunnel = tunnel.map(|hostname| Route::WebSocket {
        url: format!("https://{hostname}"),
        headers: headers
            .into_iter()
            .map(|(name, value)| tether_ffi::RouteHeader { name, value })
            .collect(),
        proxy,
    });
    std::iter::once(first).chain(tunnel).collect()
}

/// What the tunnel's WebSocket carries through Cloudflare Access: this
/// device's service token for the tunnel's account, else the token a
/// browser sign-in left for that hostname (Decisions/0026). Nothing kept
/// is nothing sent, and Access asks for a sign-in.
fn access_headers(host: &Host) -> Vec<(String, String)> {
    use tether_desktop::cloudflare::access;
    let Some(hostname) = host.tunnel.as_deref() else { return Vec::new() };
    let read = |item: &str| secrets::read(secrets::CREDENTIALS, item).ok().flatten();
    let devices = read(access::DEVICE_ITEM).map(|text| access::parse_devices(&text));
    let app_token = read(&access::app_token_item(hostname));
    access::headers(
        host.tunnel_account.as_deref(),
        &devices.unwrap_or_default(),
        app_token.as_deref(),
        chrono::Utc::now().timestamp(),
    )
}

/// The proxy Settings ▸ Network gives a tunnel to `hostname`, as the URL
/// the SDK reads. A manual address that is not one is handed on as typed,
/// for the SDK to refuse by name — never quietly taken for direct.
pub(crate) fn tunnel_proxy(hostname: &str) -> Option<String> {
    use tether_desktop::network::{Network, Proxy, system_rules};
    let network = Network::load();
    let environment = tether_tunnel::ProxyRules::from_environment();
    match network.proxy_for(hostname, &environment, &system_rules) {
        Ok(proxy) => proxy.map(|(server, _)| server.url()),
        Err(_) => match network.proxy {
            Proxy::Manual(address) => Some(address),
            _ => None,
        },
    }
}

/// What the host bar says about the way a session came, when it is not
/// the host's own address: through its jump hosts, or through its tunnel.
/// `route` is the place [`routes`] gave it; `None` says nothing.
pub fn route_label(host: &Host, hosts: &[Host], route: Option<u32>) -> Option<String> {
    match route? {
        0 if host.jumps.is_empty() => None,
        0 => {
            let names: Vec<String> = host
                .jumps
                .iter()
                .map(|id| {
                    hosts
                        .iter()
                        .find(|hop| &hop.id == id)
                        .map_or_else(|| id.clone(), Host::display_name)
                })
                .collect();
            Some(format!("Through {}", names.join(" → ")))
        }
        1 => host.tunnel.as_ref().map(|tunnel| format!("Through tunnel {tunnel}")),
        _ => None,
    }
}

/// A jump host's login: its own keys, its own saved password and code,
/// and its own questions, named by the hop so a person knows which machine
/// asks. Nothing given for the destination is offered to it (Decisions/0019).
fn hop(jump: &Host, asker: &Asker, verified: &Arc<Mutex<Option<String>>>) -> tether_ffi::Jump {
    let Keys { mut offered, .. } = keys(jump, asker);
    let password = saved_password(jump);
    if let Some(password) = password.clone() {
        offered.push(Secret::Password { password });
    }
    let prompter = Arc::new(Prompter {
        asker: asker.clone(),
        password,
        code: code_source(jump),
        verified: verified.clone(),
        via: Some(jump.address()),
        state: Mutex::new(Rounds::default()),
    });
    offered.push(Secret::Interactive { prompter });
    tether_ffi::Jump {
        host: jump.hostname.clone(),
        port: jump.port,
        user: jump.username.clone(),
        secrets: offered,
    }
}

/// Where a one-time code comes from (`savedAnswer`).
enum Code {
    /// The seed this device keeps.
    Seed(Totp),
    /// A seed is bound on this device and could not be read: the person is
    /// asked, and told why (`savedCodeProblem`), not asked as though there
    /// were none.
    Unreadable,
    /// The MFA Device the host names, asked for each login. This device's
    /// own seed, if it has one, answers when that device is this one.
    Device { host: String, seed: Option<String> },
}

/// The prompt a code answers, and where the code comes from.
fn code_source(host: &Host) -> Option<(String, Code)> {
    if host.cross_device_otp {
        let seed = host.otp.as_ref().map(|otp| otp.secret.clone());
        return Some((host.otp_prompt.clone()?, Code::Device { host: host.id.clone(), seed }));
    }
    let otp = host.otp.as_ref()?;
    let code = match stored_seed(&otp.secret) {
        Ok(seed) => Code::Seed(seed),
        Err(problem) => {
            // The keychain's reason names the item, never what it holds.
            eprintln!("tether-desktop: one-time code: {problem}");
            Code::Unreadable
        }
    };
    Some((otp.prompt.clone(), code))
}

/// The seed kept for `secret`, or why it cannot be had. An unsigned build
/// lands here: the data-protection keychain gives the app's items only to
/// a build signed into its access group.
fn stored_seed(secret: &str) -> Result<Totp, String> {
    let text = secrets::read(secrets::CREDENTIALS, secret)?
        .ok_or_else(|| "no seed is kept in this device's keychain".to_owned())?;
    Totp::stored(&text).ok_or_else(|| "the seed kept in the keychain is not one".to_owned())
}

/// What a login says over the code field when it could not fill it.
const MANUALLY: &str = "Enter your code manually.";
const UNREACHABLE: &str = "The approving device is not reachable.";
const NO_SAVED_CODE: &str = "No code is saved on this device.";

/// The private keys a login offers, by name, and why this device's key
/// could not be offered when the keychain would not give it.
struct Keys {
    names: Vec<String>,
    offered: Vec<Secret>,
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
            let unlock = Arc::new(Unlocker { asker: asker.clone(), name: name.clone() });
            Secret::PrivateKey { pem: pem.clone(), passphrase: None, unlock: Some(unlock) }
        })
        .collect();
    let names = found.into_iter().map(|(_, name)| name).collect();
    Keys { names, offered, unread }
}

/// `KnownHosts.verdict`, and the Trust question for a key never seen.
struct Trust {
    asker: Asker,
    /// Why a changed key was refused, for the failure the person is shown.
    refusal: Arc<Mutex<Option<String>>>,
    declined: Arc<AtomicBool>,
    /// The machine the login is for. A jump host's key is checked like any
    /// other, but `confirm` is a question about this one alone.
    destination: (String, u16),
    confirm: Option<(String, String)>,
    /// The host key, once trusted: what the MFA Device is asked about.
    verified: Arc<Mutex<Option<String>>>,
}

#[async_trait::async_trait]
impl HostTrust for Trust {
    async fn trusts(&self, host: HostIdentity) -> bool {
        let pins_path = known_hosts::pins_path();
        let pins = match pins_path.as_deref().map(known_hosts::load_pins).transpose() {
            Ok(pins) => pins.unwrap_or_default(),
            Err(error) => {
                if let Ok(mut refusal) = self.refusal.lock() {
                    *refusal = Some(format!("Could not read saved host keys: {error}"));
                }
                return false;
            }
        };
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
            Verdict::Trusted => {}
            Verdict::Changed(reason) => {
                if let Ok(mut refusal) = self.refusal.lock() {
                    *refusal = Some(reason);
                }
                return false;
            }
            Verdict::Unknown => {
                let mut question =
                    login::trust(&host.host, host.port, &host.algorithm, &host.fingerprint);
                // `ssh` knows this host by a key of another type: say so.
                if let Some(other) =
                    known_hosts::other_keys(&system, &host.host, host.port, &host.algorithm)
                {
                    question.message = Some(match question.message.take() {
                        Some(key) => format!("{key}\n{other}"),
                        None => other,
                    });
                }
                if self.asker.ask(question).await.is_none() {
                    self.declined.store(true, Ordering::Relaxed);
                    return false;
                }
                if let Some(path) = pins_path
                    && let Err(error) = known_hosts::remember(
                        &path,
                        &host.host,
                        host.port,
                        &host.algorithm,
                        &host.fingerprint,
                    )
                {
                    if let Ok(mut refusal) = self.refusal.lock() {
                        *refusal = Some(format!("Could not save the host key: {error}"));
                    }
                    return false;
                }
            }
        }
        let is_destination =
            (host.host.as_str(), host.port) == (self.destination.0.as_str(), self.destination.1);
        if is_destination && !self.confirmed(&host.fingerprint).await {
            return false;
        }
        if let Ok(mut verified) = self.verified.lock() {
            *verified = Some(host.fingerprint);
        }
        true
    }
}

impl Trust {
    /// Authenticate to…, when the host's profile asks first.
    async fn confirmed(&self, fingerprint: &str) -> bool {
        let Some((name, address)) = &self.confirm else { return true };
        let question = Dialog::confirm(
            format!("Authenticate to {name}?"),
            Some(format!("{address}\n{fingerprint}")),
            "Authenticate",
            tether_desktop::dialog::Role::Confirm,
            Vec::new(),
        );
        if self.asker.ask(question).await.is_none() {
            self.declined.store(true, Ordering::Relaxed);
            return false;
        }
        true
    }
}

/// Keyboard-interactive rounds (`AuthenticationCoordinator.answer`): what
/// this device can answer it answers — the account password, or the code
/// for the exact prompt a seed or the MFA Device is for, alone in its round
/// — and the rest is one question. An answer given without asking that is
/// asked for again was refused, so the next time the person is asked.
struct Prompter {
    asker: Asker,
    password: Option<String>,
    code: Option<(String, Code)>,
    verified: Arc<Mutex<Option<String>>>,
    /// The jump host asking, by address; `None` for the destination, whose
    /// name the login is already in front of.
    via: Option<String>,
    state: Mutex<Rounds>,
}

#[derive(Default)]
struct Rounds {
    /// Prompt titles answered without asking last round.
    saved: Vec<String>,
    /// An account password the person typed.
    typed: Option<String>,
    /// Why a code could not be filled in, said once over the field.
    problem: Option<&'static str>,
}

impl Prompter {
    async fn saved_answer(&self, prompt: &Prompt, alone: bool) -> Option<String> {
        if let Some(password) = &self.password
            && login::is_account_password(prompt)
        {
            return Some(password.clone());
        }
        let (wanted, code) = self.code.as_ref()?;
        // Trimmed, as the Mac app compares them: a server's `Verification
        // code: ` is the profile's `Verification code:`.
        if !alone || prompt.echo || prompt.text.trim() != wanted.trim() {
            return None;
        }
        let answered = match code {
            Code::Seed(seed) => Ok(seed.now()),
            Code::Unreadable => Err(MANUALLY),
            Code::Device { host, seed } => self.device_code(host, seed.as_deref()).await,
        };
        answered.map_err(|problem| self.note(problem)).ok()
    }

    /// The MFA Device's code for the host key just trusted (`requestOTP`).
    async fn device_code(&self, host: &str, seed: Option<&str>) -> Result<String, &'static str> {
        let verified = self.verified.lock().ok().and_then(|key| key.clone());
        let fingerprint = verified.ok_or(UNREACHABLE)?;
        match platform::device_code(host, &fingerprint).await {
            Ok(DeviceCode::Code(code)) => Ok(code),
            Ok(DeviceCode::ThisDevice) => seed
                .and_then(|seed| stored_seed(seed).ok())
                .map(|seed| seed.now())
                .ok_or(NO_SAVED_CODE),
            Err(CodeProblem::Unreachable) => Err(UNREACHABLE),
            Err(CodeProblem::Failed) => Err(MANUALLY),
        }
    }

    fn note(&self, problem: &'static str) {
        if let Ok(mut state) = self.state.lock() {
            state.problem = Some(problem);
        }
    }

    /// What this device answers on its own: the answers so far, the
    /// prompts left to ask, and the titles it answered.
    async fn answer_saved(
        &self,
        prompts: &[Prompt],
        titles: &[String],
        refused: &[String],
    ) -> (Vec<String>, Vec<usize>, Vec<String>) {
        let mut answers = vec![String::new(); prompts.len()];
        let (mut open, mut saved) = (Vec::new(), Vec::new());
        for (index, prompt) in prompts.iter().enumerate() {
            let answer = if refused.contains(&titles[index]) {
                None
            } else {
                self.saved_answer(prompt, prompts.len() == 1).await
            };
            match answer {
                Some(answer) => {
                    answers[index] = answer;
                    saved.push(titles[index].clone());
                }
                None => open.push(index),
            }
        }
        (answers, open, saved)
    }

    /// The prompts left, in one question. `false` when it went unanswered.
    async fn ask_open(
        &self,
        prompts: &[Prompt],
        open: &[usize],
        instruction: &str,
        notice: Option<&str>,
        answers: &mut [String],
    ) -> bool {
        let asked: Vec<Prompt> = open.iter().map(|index| prompts[*index].clone()).collect();
        // A hop's question names the hop: "Password" alone would read as the
        // destination's.
        let instruction = match &self.via {
            Some(via) if instruction.trim().is_empty() => via.clone(),
            Some(via) => format!("{via}\n{}", instruction.trim()),
            None => instruction.to_owned(),
        };
        let Some(reply) = self.asker.ask(login::prompts(&asked, &instruction, notice)).await else {
            return false;
        };
        if reply.values.len() != open.len() {
            return false;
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
        true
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
        let (mut answers, open, saved) = self.answer_saved(&prompts, &titles, &refused).await;
        if !open.is_empty() {
            let problem = self.state.lock().ok().and_then(|mut state| state.problem.take());
            let notice = open
                .iter()
                .any(|index| refused.contains(&titles[*index]))
                .then_some(MANUALLY)
                .or(problem);
            if !self.ask_open(&prompts, &open, &instruction, notice, &mut answers).await {
                return Vec::new();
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
pub async fn on_lease(
    session: Arc<Session>,
    launch: Option<HistoryLaunch>,
) -> Option<Arc<Session>> {
    let connection = session.connection()?;
    connection
        .open_shell(
            TERM.into(),
            80,
            24,
            SCROLLBACK,
            launch.and_then(HistoryLaunch::archive),
            CancellationToken::new(),
        )
        .await
        .ok()
}

#[cfg(test)]
mod asker_tests {
    use std::future::Future;
    use std::task::{Context, Poll, Waker};

    use super::*;

    #[test]
    fn a_ui_task_can_ask_without_entering_tokio() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let (questions, mut inbox) = mpsc::unbounded_channel();
        let asker = Asker { pane: None, questions, runtime: runtime.handle().clone() };
        let mut reply = std::pin::pin!(asker.ask(login::password("Test host", "localhost")));
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(reply.as_mut().poll(&mut cx), Poll::Pending);
        let question = inbox.try_recv().unwrap();
        question.shown.send(()).unwrap();
        question
            .answer
            .send(Some(Reply { action: 1, values: vec!["test password".into()] }))
            .unwrap();
        let Poll::Ready(Some(answer)) = reply.as_mut().poll(&mut cx) else {
            panic!("the UI task did not receive the answer");
        };
        assert_eq!(answer.values, ["test password"]);
    }

    /// Two questions, one sheet at a time: the second waits longer than its
    /// limit behind the first and is still answerable once it is shown.
    #[test]
    fn a_queued_question_does_not_run_out_before_it_is_shown() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let (questions, mut inbox) = mpsc::unbounded_channel();
        let asker = Asker { pane: None, questions, runtime: runtime.handle().clone() };
        let limit = Duration::from_millis(40);
        runtime.block_on(async {
            let waiting = asker.clone();
            let queued = tokio::spawn(async move {
                waiting.ask_within(login::password("Test host", "localhost"), limit).await
            });
            let question = inbox.recv().await.unwrap();
            tokio::time::sleep(limit * 3).await;
            assert!(!queued.is_finished());
            question.shown.send(()).unwrap();
            question.answer.send(Some(Reply { action: 1, values: vec!["late".into()] })).unwrap();
            assert_eq!(queued.await.unwrap().unwrap().values, ["late"]);

            // Shown and left alone, it does run out.
            let unanswered = asker.ask_within(login::password("Test host", "localhost"), limit);
            let shown = async {
                let question = inbox.recv().await.unwrap();
                question.shown.send(()).unwrap();
                // Kept open: nobody answers.
                question.answer
            };
            let (reply, _answer) = tokio::join!(unanswered, shown);
            assert_eq!(reply, None);
        });
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;

    fn hop() -> tether_ffi::Jump {
        tether_ffi::Jump {
            host: "bastion".into(),
            port: 22,
            user: "ada".into(),
            secrets: Vec::new(),
        }
    }

    #[test]
    fn the_host_bar_names_a_route_only_when_it_is_not_the_address() {
        let bastion = Host { id: "B".into(), label: "bastion".into(), ..Host::local() };
        let mut host = Host { id: "A".into(), label: "box".into(), ..Host::local() };
        let hosts = [bastion.clone(), host.clone()];
        assert_eq!(route_label(&host, &hosts, Some(0)), None);
        assert_eq!(route_label(&host, &hosts, None), None);
        host.jumps = vec!["B".into()];
        host.tunnel = Some("box.tunnel.example".into());
        assert_eq!(route_label(&host, &hosts, Some(0)).as_deref(), Some("Through bastion"));
        assert_eq!(
            route_label(&host, &hosts, Some(1)).as_deref(),
            Some("Through tunnel box.tunnel.example")
        );
    }

    #[test]
    fn the_address_comes_first_and_the_tunnel_after_it() {
        assert!(matches!(
            routes(Vec::new(), None, None, Vec::new()).as_slice(),
            [Route::Direct { proxy: None }]
        ));
        let both = routes(
            vec![hop()],
            Some("box.example.org"),
            Some("http://p.lab:3128".into()),
            vec![("cf-access-token".into(), "jwt".into())],
        );
        let [Route::Jumps { jumps }, Route::WebSocket { url, headers, proxy: Some(proxy) }] =
            both.as_slice()
        else {
            panic!("jumps, then the tunnel");
        };
        assert_eq!(jumps.len(), 1);
        assert_eq!(url, "https://box.example.org");
        assert_eq!(headers.len(), 1);
        assert_eq!(
            (headers[0].name.as_str(), headers[0].value.as_str()),
            ("cf-access-token", "jwt")
        );
        assert_eq!(proxy, "http://p.lab:3128", "the tunnel's proxy, and only the tunnel's");
        assert!(matches!(
            routes(Vec::new(), Some("box.example.org"), None, Vec::new()).as_slice(),
            [Route::Direct { .. }, Route::WebSocket { .. }]
        ));
    }
}

#[cfg(test)]
mod prompter_tests {
    use super::*;

    fn prompter(code: Code, asker: Asker) -> Prompter {
        Prompter {
            asker,
            password: None,
            code: Some(("Code: ".into(), code)),
            verified: Arc::new(Mutex::new(None)),
            via: None,
            state: Mutex::new(Rounds::default()),
        }
    }

    /// The server's `Verification code: ` is the profile's
    /// `Verification code:` — the Mac app trims both, and so does this.
    #[test]
    fn a_seed_answers_its_prompt_whatever_space_follows_it() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let (questions, _inbox) = mpsc::unbounded_channel();
        let asker = Asker { pane: None, questions, runtime: runtime.handle().clone() };
        let seed = Totp::stored(r#"{"secret":"MTIzNDU2Nzg5MDEyMzQ1Njc4OTA="}"#).unwrap();
        let expected = seed.now();
        let mut prompter = prompter(Code::Seed(seed), asker);
        prompter.code = Some(("Verification code:".into(), prompter.code.take().unwrap().1));
        let asked = vec![AuthPrompt { text: "Verification code: ".into(), echo: false }];
        let answers = runtime.block_on(prompter.answer(String::new(), asked));
        assert_eq!(answers, [expected]);
    }

    /// A seed this device has and cannot read is not a code nobody saved:
    /// the person is asked, and told to type it.
    #[test]
    fn an_unreadable_seed_asks_and_says_why() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let (questions, mut inbox) = mpsc::unbounded_channel();
        let asker = Asker { pane: None, questions, runtime: runtime.handle().clone() };
        let prompter = prompter(Code::Unreadable, asker);
        let asked = vec![AuthPrompt { text: "Code: ".into(), echo: false }];
        let answers = runtime.block_on(async {
            let shown = async {
                let question = inbox.recv().await.unwrap();
                assert_eq!(question.dialog.message.as_deref(), Some(MANUALLY));
                question.shown.send(()).unwrap();
                question
                    .answer
                    .send(Some(Reply { action: 1, values: vec!["654321".into()] }))
                    .unwrap();
            };
            tokio::join!(prompter.answer(String::new(), asked), shown).0
        });
        assert_eq!(answers, ["654321"]);
    }

    /// With no trusted host key there is nothing to ask the MFA Device
    /// about: the person is asked, and told why.
    #[test]
    fn a_device_code_without_a_trusted_key_is_asked_for_with_the_reason() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let (questions, mut inbox) = mpsc::unbounded_channel();
        let asker = Asker { pane: None, questions, runtime: runtime.handle().clone() };
        let prompter = prompter(Code::Device { host: "H".into(), seed: None }, asker);
        let asked = vec![AuthPrompt { text: "Code: ".into(), echo: false }];
        let answers = runtime.block_on(async {
            let shown = async {
                let question = inbox.recv().await.unwrap();
                assert_eq!(question.dialog.message.as_deref(), Some(UNREACHABLE));
                question.shown.send(()).unwrap();
                let reply = Reply { action: 1, values: vec!["123456".into()] };
                question.answer.send(Some(reply)).unwrap();
            };
            tokio::join!(prompter.answer(String::new(), asked), shown).0
        });
        assert_eq!(answers, ["123456"]);
        // Said once: the next round is not told again.
        assert!(prompter.state.lock().unwrap().problem.is_none());
    }
}
