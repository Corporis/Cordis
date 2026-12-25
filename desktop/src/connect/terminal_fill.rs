//! An `ssh` typed in a terminal here, given the password or the one-time
//! code saved for the host it goes to.
//!
//! The question comes through askpass like a login's of Cordis's own, but
//! nobody here started it: who asks is read from the system
//! (`terminal_ssh`), where it goes from `ssh -G`, and only a host in the
//! library, saved under that very address, port and user, is answered for.
//! `ssh` has checked the host's key by then. Everything else is left to the
//! person: the relay asks in the terminal.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;

use cordis_core::SshClient;
use cordis_desktop_core::askpass::{Question, Request, Response};
use cordis_desktop_core::hosts::{Confirmation, Host};
use cordis_desktop_core::login::{self, Prompt, Saved};
use cordis_desktop_core::network::Network;
use cordis_desktop_core::openssh::{self as plan, Plan};
use cordis_desktop_core::terminal_ssh::{self, Asking};
use cordis_plugin::saved_logins;
use tokio::sync::{mpsc, oneshot};

use super::prompter::{Code, code_source};
use super::{Asker, openssh, saved_password};
use crate::askpass_server;

/// What only the window has: the hosts as they are now, and its questions.
pub(crate) struct Known {
    pub(crate) hosts: Vec<Host>,
    pub(crate) asker: Asker,
}

type Wanted = mpsc::UnboundedSender<oneshot::Sender<Known>>;

static WINDOW: Mutex<Option<Wanted>> = Mutex::new(None);

/// Each request for [`Known`], for the window to answer while it is open.
pub(crate) fn wanted() -> mpsc::UnboundedReceiver<oneshot::Sender<Known>> {
    let (sender, wanted) = mpsc::unbounded_channel();
    if let Ok(mut window) = WINDOW.lock() {
        *window = Some(sender);
    }
    wanted
}

async fn known() -> Option<Known> {
    let (sender, known) = oneshot::channel();
    WINDOW.lock().ok()?.as_ref()?.send(sender).ok()?;
    known.await.ok()
}

/// What a shell here is started with so that its `ssh` asks Cordis first.
/// Nothing when the person turned it off, or has an askpass of their own.
/// Must be called on the session runtime, as [`askpass_server::register`].
pub(super) fn environment() -> Vec<(String, String)> {
    if std::env::var_os(saved_logins::PROGRAM).is_some() || !Network::load().fill {
        return Vec::new();
    }
    // Without the relay's own executable there is none for a terminal:
    // Cordis's would be an app again (`askpass::from_terminal`).
    let Some(relay) = askpass_server::helper() else { return Vec::new() };
    match askpass_server::terminal_socket() {
        Ok(socket) => vec![
            (saved_logins::PROGRAM.into(), relay.to_string_lossy().into_owned()),
            (saved_logins::ALWAYS.into(), "force".into()),
            (saved_logins::SOCKET.into(), socket.to_string_lossy().into_owned()),
        ],
        Err(error) => {
            eprintln!("cordis-desktop: saved logins in terminals: {error}");
            Vec::new()
        }
    }
}

/// The answer for the process at the other end, or nothing: the relay then
/// asks in the terminal.
pub(crate) async fn answer(peer: Option<u32>, request: &Request) -> Response {
    find(peer, request).await.unwrap_or_default()
}

async fn find(peer: Option<u32>, request: &Request) -> Option<Response> {
    if request.confirm || !Network::load().fill {
        return None;
    }
    let Question::Prompt { text } = Question::of(&request.prompt) else { return None };
    let ssh = SshClient::system_program();
    let Asking { command, run } =
        terminal_ssh::asking(peer?, &askpass_server::helper()?, Path::new(&ssh))?;
    let resolved =
        openssh::resolve(&Plan { target: command.target.clone(), args: command.route }).await?;
    let Known { hosts, asker } = known().await?;
    let host = plan::named(&hosts, &command.target, &resolved)?;
    let prompt = Prompt { text, echo: false };
    let (saved, secret) = match saved_for(host, &prompt)? {
        Ok(found) => found,
        Err(problem) => return Some(Response { answer: None, note: Some(problem) }),
    };
    let what = match saved {
        Saved::Password => "password",
        Saved::Code => "code",
    };
    let name = host.display_name();
    if runs(|runs| runs.answered(run, what))? {
        let note = format!("Cordis: {name} did not accept the saved {what}.");
        return Some(Response { answer: None, note: Some(note) });
    }
    if host.confirmation != Confirmation::Automatic && !runs(|runs| runs.approved(run))? {
        asker.ask(login::authenticate(&name, host.address())).await?;
        runs(|runs| runs.approve(run))?;
    }
    runs(|runs| runs.answer(run, what))?;
    let note = format!("Cordis: filled in the saved {what} for {name}.");
    Some(Response { answer: Some(secret), note: Some(note) })
}

/// What is saved for `host` that answers `prompt`, or why it cannot be read.
/// A code another device has is not asked for: it is given for a host key
/// Cordis itself trusted.
fn saved_for(host: &Host, prompt: &Prompt) -> Option<Result<(Saved, String), String>> {
    if login::is_account_password(prompt) {
        return saved_password(host).map(|password| Ok((Saved::Password, password)));
    }
    let (wanted, code) = code_source(host)?;
    login::saved_for(prompt, true, false, Some(&wanted))?;
    match code {
        Code::Seed(seed) => Some(Ok((Saved::Code, seed.now()))),
        Code::Unreadable => Some(Err(format!(
            "Cordis: the code saved for {} could not be read.",
            host.display_name()
        ))),
        Code::Device { .. } => None,
    }
}

/// One run of `ssh` (`Asking::run`).
type Run = (u32, u64);

#[derive(Default)]
struct Told {
    run: Run,
    answered: Vec<&'static str>,
    approved: bool,
}

/// What each `ssh` was told. An answer asked for again was refused: the
/// next time it is the person's, not the same one until the host locks
/// the account.
#[derive(Default)]
struct Runs(VecDeque<Told>);

/// How many are remembered: more than wait for an answer at once.
const REMEMBERED: usize = 64;

static RUNS: Mutex<Runs> = Mutex::new(Runs(VecDeque::new()));

fn runs<T>(act: impl FnOnce(&mut Runs) -> T) -> Option<T> {
    RUNS.lock().ok().map(|mut runs| act(&mut runs))
}

impl Runs {
    fn told(&self, run: Run) -> Option<&Told> {
        self.0.iter().find(|told| told.run == run)
    }

    fn answered(&self, run: Run, what: &str) -> bool {
        self.told(run).is_some_and(|told| told.answered.contains(&what))
    }

    fn approved(&self, run: Run) -> bool {
        self.told(run).is_some_and(|told| told.approved)
    }

    fn entry(&mut self, run: Run) -> &mut Told {
        let at = self.0.iter().position(|told| told.run == run).unwrap_or_else(|| {
            if self.0.len() == REMEMBERED {
                self.0.pop_front();
            }
            self.0.push_back(Told { run, ..Told::default() });
            self.0.len() - 1
        });
        &mut self.0[at]
    }

    fn answer(&mut self, run: Run, what: &'static str) {
        self.entry(run).answered.push(what);
    }

    fn approve(&mut self, run: Run) {
        self.entry(run).approved = true;
    }
}

#[cfg(test)]
mod tests {
    use cordis_desktop_core::askpass::terminal;

    use super::*;

    #[test]
    fn an_answer_is_given_once_to_each_run() {
        let mut runs = Runs::default();
        let (first, again) = ((7, 100), (7, 200));
        assert!(!runs.answered(first, "password"));
        runs.answer(first, "password");
        assert!(runs.answered(first, "password"));
        // The code after the password, and another ssh with the same number.
        assert!(!runs.answered(first, "code"));
        assert!(!runs.answered(again, "password"));
        runs.approve(first);
        assert!(runs.approved(first) && !runs.approved(again));
        for pid in 0..REMEMBERED as u32 {
            runs.answer((1000 + pid, 1), "code");
        }
        assert_eq!(runs.0.len(), REMEMBERED);
        assert!(!runs.answered(first, "password"));
    }

    #[test]
    fn a_question_from_no_process_or_about_a_key_is_the_person_s() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let ask = |prompt: &str, peer| {
            let request =
                Request { token: terminal::TOKEN.into(), prompt: prompt.into(), confirm: false };
            runtime.block_on(answer(peer, &request))
        };
        // This test is not the relay, whatever it says.
        assert_eq!(ask("Password: ", Some(std::process::id())), Response::default());
        assert_eq!(ask("Password: ", None), Response::default());
        assert_eq!(ask("Enter passphrase for key '/k': ", None), Response::default());
    }
}
