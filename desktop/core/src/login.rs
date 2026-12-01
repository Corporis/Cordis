//! The questions a login asks, worded as the Mac app words them
//! (`HandshakeQuestion`, `ConnectionDialog`). A title is the action; the
//! verb is the button; a prompt the server sent is shown, never parsed for
//! meaning beyond whether it asks for the account password.

use crate::dialog::{Action, Dialog, Field, FieldKind};

/// One question from a keyboard-interactive round.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    pub echo: bool,
}

/// A new host key: named by the address it was offered for, and shown the
/// way an administrator would publish it.
pub fn trust(host: &str, port: u16, algorithm: &str, fingerprint: &str) -> Dialog {
    let place = if port == 22 { host.to_owned() } else { format!("{host}:{port}") };
    Dialog::new(
        format!("Trust {place}?"),
        Some(format!("{algorithm}\n{fingerprint}")),
        Vec::new(),
        vec![Action::cancel("Reject"), Action::confirm("Trust")],
    )
}

/// A key's passphrase, asked once the server said it would take the key.
pub fn passphrase(key: &str, fingerprint: Option<&str>, attempt: u32) -> Dialog {
    let notice = (attempt > 1).then(|| "The passphrase was not accepted.".to_owned());
    Dialog::new(
        format!("Unlock {key}"),
        notice.or_else(|| fingerprint.map(str::to_owned)),
        vec![Field::new("Passphrase", FieldKind::Password)],
        vec![Action::cancel("Cancel"), Action::confirm("Unlock")],
    )
}

/// A keyboard-interactive round, titled by the host it logs in to. Each
/// prompt is the placeholder of its own field. The instruction is shown when
/// it says more than a field does.
pub fn prompts(place: &str, prompts: &[Prompt], instruction: &str, notice: Option<&str>) -> Dialog {
    let fields: Vec<Field> =
        prompts.iter().map(|prompt| Field::new(label_of(prompt), kind_of(prompt))).collect();
    let words = instruction.trim().trim_end_matches([':', '：']).trim();
    let repeats = fields.iter().any(|field| field.placeholder == words);
    let message =
        notice.map(str::to_owned).or_else(|| (!words.is_empty() && !repeats).then(|| words.into()));
    Dialog::new(place, message, fields, vec![Action::cancel("Cancel"), Action::confirm("Continue")])
}

/// A field's placeholder: the prompt, and the account password as one
/// whatever the server called it (`ada@lab's password`).
fn label_of(prompt: &Prompt) -> String {
    if is_account_password(prompt) { "Password".into() } else { title_of(prompt) }
}

/// A password for a host with no key and nothing saved.
pub fn password(display: &str, address: &str) -> Dialog {
    Dialog::new(
        display,
        Some(address.to_owned()),
        vec![Field::new("Password", FieldKind::Password)],
        vec![Action::cancel("Cancel"), Action::confirm("Connect")],
    )
}

/// A tunnel whose Access wants a sign-in before it carries the login: the
/// browser does it (Decisions/0026).
pub fn sign_in(display: &str) -> Dialog {
    Dialog::new(
        format!("Sign In to Reach {display}"),
        None,
        Vec::new(),
        vec![Action::cancel("Not Now"), Action::confirm("Sign In")],
    )
}

/// What went wrong while connecting, and the way back in. A tab that never
/// showed a screen closes on the way out; one that did is set aside.
pub fn could_not_connect(display: &str, reason: &str, keeps_screen: bool) -> Dialog {
    Dialog::new(
        format!("Could Not Connect to {display}"),
        Some(reason.to_owned()),
        Vec::new(),
        vec![
            Action::cancel(if keeps_screen { "Not Now" } else { "Close" }),
            Action::confirm("Retry"),
        ],
    )
}

/// A connection that was up and went away.
pub fn lost(display: &str, reason: &str, local: bool) -> Dialog {
    Dialog::new(
        format!("Connection to {display} Lost"),
        Some(reason.to_owned()),
        Vec::new(),
        vec![
            Action::cancel("Not Now"),
            Action::confirm(if local { "Restart" } else { "Reconnect" }),
        ],
    )
}

/// Why a connection went away, as a person is told it: the cause after
/// "The connection was lost.", as a sentence of its own — a backend's
/// "the shell closed" reads "The shell closed."
pub fn lost_because(cause: &str) -> String {
    let cause = cause.trim();
    let mut chars = cause.chars();
    let Some(first) = chars.next() else { return "The connection was lost.".into() };
    let mut sentence: String = first.to_uppercase().chain(chars).collect();
    if !sentence.ends_with(['.', '!', '?']) {
        sentence.push('.');
    }
    format!("The connection was lost. {sentence}")
}

/// Why a connection failed, in the words a person is shown (the Swift
/// facade's `errorDescription`). `keys` names the credentials offered, by
/// position, so a key that was left out is named.
pub fn describe(error: &tether_core::TetherError, keys: &[String]) -> String {
    use tether_core::TetherError as E;
    use tether_core::ssh::KeyError;
    match error {
        E::Cancelled => "Cancelled.".into(),
        E::TimedOut { millis } => format!("Timed out after {millis}ms."),
        E::Unreachable { cause, .. } => format!("Could not reach the host. {cause}"),
        E::SignInRequired { host, .. } => format!("{host} needs you to sign in first."),
        E::RouteUnusable { cause } => format!("The route cannot be used. {cause}"),
        E::HostRejected { .. } => "The host key was not trusted.".into(),
        E::AuthenticationFailed { remaining, skipped } => {
            let refused = if remaining.is_empty() {
                "Authentication failed.".to_owned()
            } else {
                format!("Authentication failed. The server accepts: {}.", remaining.join(", "))
            };
            let keys = skipped.iter().map(|key| {
                let name = keys.get(key.position).cloned().or_else(|| key.fingerprint.clone());
                let why = match &key.problem {
                    KeyError::Unreadable { .. } => {
                        "it is not a private key that can be read".to_owned()
                    }
                    KeyError::Unsupported { what } => format!("{what} are not supported"),
                    KeyError::Locked => "it needs a passphrase that was not given".to_owned(),
                    KeyError::WrongPassphrase => "the passphrase was not accepted".to_owned(),
                };
                format!("{} was not used: {why}.", name.unwrap_or_else(|| "A key".into()))
            });
            std::iter::once(refused).chain(keys).collect::<Vec<_>>().join(" ")
        }
        E::MoreFactorsNeeded { remaining } => {
            format!("Another factor is needed: {}.", remaining.join(", "))
        }
        E::NothingToOffer => "No credentials were offered.".into(),
        E::ShellRefused { cause } => format!("Could not open a shell. {cause}"),
        E::Unsupported { what } => format!("This device does not offer {what}."),
        E::Disconnected { cause } => lost_because(&cause.to_string()),
        E::SessionEnded => "The session has ended.".into(),
        E::Protocol { cause } => {
            let cause = cause.trim();
            if cause.is_empty() { "Protocol failure.".into() } else { cause.to_owned() }
        }
        // `ssh`'s own words: it said what failed better than a paraphrase.
        E::OpenSshLogin { cause } => cause.trim().to_owned(),
    }
}

/// A refused login asks for the password again rather than resend one.
pub fn refused(error: &tether_core::TetherError) -> bool {
    use tether_core::TetherError as E;
    match error {
        E::AuthenticationFailed { .. } | E::MoreFactorsNeeded { .. } | E::NothingToOffer => true,
        // `Permission denied (publickey,password).` is how `ssh` ends a refusal.
        E::OpenSshLogin { cause } => cause.contains("Permission denied"),
        _ => false,
    }
}

/// The server's prompt without a trailing colon (`promptDialogTitle`).
pub fn title_of(prompt: &Prompt) -> String {
    let title = prompt.text.trim().trim_end_matches([':', '：']).trim();
    if title.is_empty() { "Continue".into() } else { title.to_owned() }
}

/// Shown when the server says so; a hidden account password is a password,
/// anything else hidden a code.
fn kind_of(prompt: &Prompt) -> FieldKind {
    if prompt.echo {
        FieldKind::Text
    } else if is_account_password(prompt) {
        FieldKind::Password
    } else {
        FieldKind::Code
    }
}

/// Whether a prompt asks for the account password — and so may be answered
/// with the one already given. Never a one-time code, never a new password.
pub fn is_account_password(prompt: &Prompt) -> bool {
    if prompt.echo {
        return false;
    }
    let folded = prompt.text.to_lowercase();
    let codes = [
        "one-time",
        "verification",
        "otp",
        "token",
        "passcode",
        "authenticator",
        "challenge",
        "re-enter",
    ];
    if codes.iter().any(|word| folded.contains(word)) {
        return false;
    }
    let changes = ["new", "retype", "again", "confirm", "verify", "repeat", "reenter"];
    if folded.split(|c: char| !c.is_alphabetic()).any(|word| changes.contains(&word)) {
        return false;
    }
    let trimmed = folded.trim().trim_matches([':', '：']).trim();
    trimmed == "password" || trimmed.starts_with("password ") || trimmed.ends_with(" password")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_connection_says_why_in_a_sentence_of_its_own() {
        assert_eq!(lost_because("the shell closed"), "The connection was lost. The shell closed.");
        assert_eq!(lost_because("Broken pipe."), "The connection was lost. Broken pipe.");
        assert_eq!(lost_because("  "), "The connection was lost.");
    }

    fn prompt(text: &str, echo: bool) -> Prompt {
        Prompt { text: text.into(), echo }
    }

    #[test]
    fn trust_names_the_address_and_shows_the_key() {
        let dialog = trust("h.example", 2222, "ssh-ed25519", "SHA256:x");
        assert_eq!(dialog.title, "Trust h.example:2222?");
        assert_eq!(dialog.message.as_deref(), Some("ssh-ed25519\nSHA256:x"));
        assert_eq!(dialog.actions[0].title, "Reject");
        assert_eq!(trust("h", 22, "a", "f").title, "Trust h?");
    }

    #[test]
    fn a_round_is_titled_by_the_host_and_each_prompt_is_in_its_field() {
        let dialog = prompts(
            "lab",
            &[prompt("Password: ", false), prompt("Verification code:", false)],
            "Password: ",
            None,
        );
        assert_eq!(dialog.title, "lab");
        assert_eq!(dialog.fields[0], Field::new("Password", FieldKind::Password));
        assert_eq!(dialog.fields[1], Field::new("Verification code", FieldKind::Code));
        // An instruction that only repeats a field says nothing.
        assert_eq!(dialog.message, None);
        let code = prompts("lab", &[prompt("Verification code: ", false)], "", None);
        assert_eq!(code.fields, vec![Field::new("Verification code", FieldKind::Code)]);
        assert_eq!(code.message, None);
        // The account password reads as one, whatever the server called it.
        let named = prompts("lab", &[prompt("ada@lab's password: ", false)], "", None);
        assert_eq!(named.fields, vec![Field::new("Password", FieldKind::Password)]);
        let told = prompts("lab", &[], "Use your key", None);
        assert_eq!(told.message.as_deref(), Some("Use your key"));
        let notice = prompts("lab", &[prompt("Code:", true)], "Use your key", Some("Again."));
        assert_eq!(notice.message.as_deref(), Some("Again."));
        assert_eq!(notice.fields, vec![Field::new("Code", FieldKind::Text)]);
    }

    #[test]
    fn only_the_account_password_is_one() {
        assert!(is_account_password(&prompt("Password:", false)));
        assert!(is_account_password(&prompt("ada's password: ", false)));
        assert!(is_account_password(&prompt("Password for ada@h:", false)));
        assert!(!is_account_password(&prompt("New password:", false)));
        assert!(!is_account_password(&prompt("Retype password:", false)));
        assert!(!is_account_password(&prompt("One-time password:", false)));
        assert!(!is_account_password(&prompt("Password:", true)));
    }

    #[test]
    fn the_passphrase_says_when_one_was_wrong() {
        assert_eq!(
            passphrase("id_ed25519", Some("SHA256:k"), 1).message.as_deref(),
            Some("SHA256:k")
        );
        assert_eq!(
            passphrase("id_ed25519", Some("SHA256:k"), 2).message.as_deref(),
            Some("The passphrase was not accepted.")
        );
    }

    #[test]
    fn a_failure_reads_as_the_mac_says_it() {
        use tether_core::ssh::KeyError;
        use tether_core::{SkippedKey, TetherError};
        let failed = TetherError::AuthenticationFailed {
            remaining: vec!["publickey".into(), "password".into()],
            skipped: vec![SkippedKey { position: 0, fingerprint: None, problem: KeyError::Locked }],
        };
        assert_eq!(
            describe(&failed, &["id_ed25519".into()]),
            "Authentication failed. The server accepts: publickey, password. id_ed25519 was not used: it needs a passphrase that was not given."
        );
        assert!(refused(&failed));
        let gone = TetherError::Unreachable { endpoint: "h:22".into(), cause: "refused".into() };
        assert_eq!(describe(&gone, &[]), "Could not reach the host. refused");
        assert!(!refused(&gone));
    }

    #[test]
    fn a_failure_closes_a_tab_that_never_showed_a_screen() {
        assert_eq!(could_not_connect("h", "refused", false).actions[0].title, "Close");
        assert_eq!(could_not_connect("h", "refused", true).actions[0].title, "Not Now");
        assert_eq!(lost("localhost", "", true).actions[1].title, "Restart");
    }
}
