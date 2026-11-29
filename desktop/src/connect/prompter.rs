//! What a login answers on its own, and what it asks: keyboard-interactive
//! rounds, one-time codes, and a key's passphrase.

use std::sync::{Arc, Mutex};

use tether_core::ssh::{Challenge, KeyDescription, KeyUnlocker};
use tether_desktop_core::hosts::Host;
use tether_desktop_core::login::{self, Prompt};
use tether_desktop_core::totp::Totp;

use super::Asker;
use crate::platform::{self, CodeProblem, DeviceCode, secrets};

/// Where a one-time code comes from (`savedAnswer`).
pub(super) enum Code {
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
pub(super) fn code_source(host: &Host) -> Option<(String, Code)> {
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

/// Keyboard-interactive rounds (`AuthenticationCoordinator.answer`): what
/// this device can answer it answers — the account password, or the code
/// for the exact prompt a seed or the MFA Device is for, alone in its round
/// — and the rest is one question. An answer given without asking that is
/// asked for again was refused, so the next time the person is asked.
pub(super) struct Prompter {
    pub(super) asker: Asker,
    pub(super) password: Option<String>,
    pub(super) code: Option<(String, Code)>,
    pub(super) verified: Arc<Mutex<Option<String>>>,
    /// The host a question is titled by: the destination's name, or a jump
    /// host's address, so a hop's "Password" does not read as the
    /// destination's.
    pub(super) place: String,
    pub(super) state: Mutex<Rounds>,
}

#[derive(Default)]
pub(super) struct Rounds {
    /// Prompt titles answered without asking last round.
    saved: Vec<String>,
    /// An account password the person typed.
    pub(super) typed: Option<String>,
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
        let question = login::prompts(&self.place, &asked, instruction, notice);
        let Some(reply) = self.asker.ask(question).await else {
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

/// `None` is the person declining, which ends the login as a decline.
#[async_trait::async_trait]
impl tether_core::ssh::Prompter for Prompter {
    async fn answer(&self, challenge: &Challenge) -> Option<Vec<String>> {
        let prompts: Vec<Prompt> = challenge
            .prompts
            .iter()
            .map(|p| Prompt { text: p.text.clone(), echo: p.echo })
            .collect();
        if prompts.is_empty() {
            return None;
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
            let instruction = &challenge.instruction;
            if !self.ask_open(&prompts, &open, instruction, notice, &mut answers).await {
                return None;
            }
        }
        if let Ok(mut state) = self.state.lock() {
            state.saved = saved;
        }
        Some(answers)
    }
}

/// A key's passphrase, asked by the key's file name.
pub(super) struct Unlocker {
    pub(super) asker: Asker,
    pub(super) name: String,
}

#[async_trait::async_trait]
impl KeyUnlocker for Unlocker {
    async fn passphrase(&self, key: &KeyDescription, attempt: u32) -> Option<String> {
        let question = login::passphrase(&self.name, key.fingerprint.as_deref(), attempt);
        self.asker.ask(question).await.and_then(|reply| reply.values.into_iter().next())
    }
}

#[cfg(test)]
mod prompter_tests {
    use tether_desktop_core::dialog::Reply;
    use tokio::sync::mpsc;

    use tether_core::ssh::Prompter as _;

    use super::*;

    /// One round of `prompts`, unechoed.
    fn asked(text: &str) -> Challenge {
        Challenge {
            name: String::new(),
            instruction: String::new(),
            prompts: vec![tether_core::ssh::Prompt { text: text.into(), echo: false }],
        }
    }

    fn prompter(code: Code, asker: Asker) -> Prompter {
        Prompter {
            asker,
            password: None,
            code: Some(("Code: ".into(), code)),
            verified: Arc::new(Mutex::new(None)),
            place: "lab".into(),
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
        let asked = asked("Verification code: ");
        let answers = runtime.block_on(prompter.answer(&asked));
        assert_eq!(answers, Some(vec![expected]));
    }

    /// A seed this device has and cannot read is not a code nobody saved:
    /// the person is asked, and told to type it.
    #[test]
    fn an_unreadable_seed_asks_and_says_why() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let (questions, mut inbox) = mpsc::unbounded_channel();
        let asker = Asker { pane: None, questions, runtime: runtime.handle().clone() };
        let prompter = prompter(Code::Unreadable, asker);
        let asked = asked("Code: ");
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
            tokio::join!(prompter.answer(&asked), shown).0
        });
        assert_eq!(answers, Some(vec!["654321".to_owned()]));
    }

    /// With no trusted host key there is nothing to ask the MFA Device
    /// about: the person is asked, and told why.
    #[test]
    fn a_device_code_without_a_trusted_key_is_asked_for_with_the_reason() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let (questions, mut inbox) = mpsc::unbounded_channel();
        let asker = Asker { pane: None, questions, runtime: runtime.handle().clone() };
        let prompter = prompter(Code::Device { host: "H".into(), seed: None }, asker);
        let asked = asked("Code: ");
        let answers = runtime.block_on(async {
            let shown = async {
                let question = inbox.recv().await.unwrap();
                assert_eq!(question.dialog.message.as_deref(), Some(UNREACHABLE));
                question.shown.send(()).unwrap();
                let reply = Reply { action: 1, values: vec!["123456".into()] };
                question.answer.send(Some(reply)).unwrap();
            };
            tokio::join!(prompter.answer(&asked), shown).0
        });
        assert_eq!(answers, Some(vec!["123456".to_owned()]));
        // Said once: the next round is not told again.
        assert!(prompter.state.lock().unwrap().problem.is_none());
    }
}
