//! The questions a login asks, and their words. A title is the action; the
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
/// way an administrator would publish it. Its one field takes the
/// fingerprint the host's site publishes, to be compared rather than read
/// by eye ([`published_differs`]).
pub fn trust(host: &str, port: u16, algorithm: &str, fingerprint: &str) -> Dialog {
    let place = if port == 22 { host.to_owned() } else { format!("{host}:{port}") };
    Dialog::new(
        format!("Trust {place}?"),
        Some(format!("{algorithm}\n{fingerprint}")),
        vec![Field::new(PUBLISHED, FieldKind::Text)],
        vec![Action::cancel("Reject"), Action::confirm("Trust")],
    )
}

/// The Trust question's field: a fingerprint to compare, never required.
const PUBLISHED: &str = "Published fingerprint (optional)";

/// Why a key trusted from `reply` is refused after all: a published
/// fingerprint was given and is another key's.
pub const NOT_PUBLISHED: &str = "The host’s key is not the published one.";

/// Whether the Trust question was answered with a published fingerprint
/// that is not `fingerprint`'s. A field left empty compares nothing.
pub fn published_differs(reply: &crate::dialog::Reply, fingerprint: &str) -> bool {
    reply.values.first().is_some_and(|given| {
        !given.trim().is_empty() && !crate::known_hosts::same_fingerprint(given, fingerprint)
    })
}

/// A host key other than the one on record: both shown, so they can be
/// compared with what the host's administrator publishes, and the new one
/// pinned only when the person says so.
pub fn key_changed(host: &str, port: u16, algorithm: &str, was: &str, now: &str) -> Dialog {
    let place = if port == 22 { host.to_owned() } else { format!("{host}:{port}") };
    Dialog::confirm(
        format!("{place}’s Key Changed"),
        Some(format!("Was {was}\nNow {algorithm} {now}")),
        "Replace",
        crate::dialog::Role::Destructive,
        Vec::new(),
    )
}

/// The link a server's banner sends the person to before the login goes
/// on, as Tailscale SSH's check mode does; asked about with [`sign_in`].
/// `None` for any other banner — a notice is not a question. Only an
/// `https` link is taken; the text is remote and untrusted.
pub fn sign_in_link(banner: &str) -> Option<String> {
    let link = banner
        .split(|c: char| c.is_whitespace() || c == '"' || c == '<' || c == '>')
        .find(|word| word.starts_with("https://") && word.len() > "https://".len())?
        .trim_end_matches(['.', ',', ')', ';']);
    (link.len() <= 2048).then(|| link.to_owned())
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
/// it says more than a field does. `account` says which password the
/// account's is, where the host's name does not (`this_mac_password`).
pub fn prompts(
    place: &str,
    prompts: &[Prompt],
    instruction: &str,
    notice: Option<&str>,
    account: Option<&str>,
) -> Dialog {
    let fields: Vec<Field> =
        prompts.iter().map(|prompt| Field::new(label_of(prompt), kind_of(prompt))).collect();
    let words = instruction.trim().trim_end_matches([':', '：']).trim();
    let repeats = fields.iter().any(|field| field.placeholder == words);
    let account = account.filter(|_| prompts.iter().any(is_account_password));
    let message = notice
        .or(account)
        .map(str::to_owned)
        .or_else(|| (!words.is_empty() && !repeats).then(|| words.into()));
    Dialog::new(place, message, fields, vec![Action::cancel("Cancel"), Action::confirm("Continue")])
}

/// A field's placeholder: the prompt, and the account password as one
/// whatever the server called it (`ada@lab's password`).
fn label_of(prompt: &Prompt) -> String {
    if is_account_password(prompt) { "Password".into() } else { title_of(prompt) }
}

/// This Mac's password: the one the person logs in to the Mac with. The
/// login is to the Mac's own `sshd`, which asks with nothing that says so,
/// and the first time nothing is saved.
pub fn this_mac_password(user: &str) -> String {
    format!("The password you log in to this Mac with, as {user}.")
}

/// After a password let This Mac in: a key instead, from now on. Said as
/// Remote Login's question is — what it changes is in the person's own
/// `~/.ssh`.
pub fn this_mac_key() -> Dialog {
    Dialog::new(
        "Log In to This Mac with a Key?",
        Some(
            "Cordis keeps a key for this Mac in its keychain and adds it to your \
             ~/.ssh/authorized_keys, let in only from this Mac. You will not be asked for \
             the password again."
                .to_owned(),
        ),
        Vec::new(),
        vec![Action::cancel("Not Now"), Action::confirm("Use a Key")],
    )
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

/// Where System Settings shows Remote Login (Sharing, its sheet open).
pub const REMOTE_LOGIN_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.Sharing-Settings.extension?Services_RemoteLogin";

/// Remote Login is off, and This Mac needs it. Like the home folder's
/// question, the one place a sentence is said: the step after it is
/// System Settings', not ours to word, and turning on a server is a thing
/// to know the reason for before doing.
pub fn remote_login() -> Dialog {
    Dialog::new(
        "Turn On Remote Login?",
        Some(
            "Cordis runs in the App Store sandbox, where a shell it started could not run your \
             own tools. With Remote Login on, macOS starts your shell instead, with everything \
             you have installed, and Cordis connects to it on this Mac. In the settings that \
             open, turn on Remote Login and allow only your account; Cordis connects when it \
             is on, and asks for the password you log in to this Mac with."
                .to_owned(),
        ),
        Vec::new(),
        vec![Action::cancel("Not Now"), Action::confirm("Open Settings")],
    )
}

/// What went wrong while connecting, and the way back in. A tab that never
/// showed a screen closes on the way out; one that did is set aside. A
/// server that may refuse by where a connection comes from also offers
/// [`MY_ADDRESS`], the action between the two.
pub fn could_not_connect(
    display: &str,
    reason: &str,
    keeps_screen: bool,
    offers_address: bool,
) -> Dialog {
    let mut actions = vec![Action::cancel(if keeps_screen { "Not Now" } else { "Close" })];
    if offers_address {
        actions.push(Action::confirm(MY_ADDRESS));
    }
    actions.push(Action::confirm("Retry"));
    Dialog::new(
        format!("Could Not Connect to {display}"),
        Some(reason.to_owned()),
        Vec::new(),
        actions,
    )
}

/// The action that looks up this device's public address
/// ([`crate::public_address`]).
pub const MY_ADDRESS: &str = "My Address";

/// A refusal that may be about where the connection comes from: a login
/// refused (a key limited by `from=`) or a server that turned it away
/// before one (`MaxStartups`, `PerSourcePenalties`, an allow list).
pub fn by_source(error: &cordis_core::CordisError) -> bool {
    use cordis_core::CordisError as E;
    match error {
        E::TurnedAway { .. } => true,
        E::OpenSshLogin { cause } => {
            refused(error) || cause.contains("kex_exchange_identification")
        }
        _ => refused(error),
    }
}

/// `reason`, with the address the internet sees this device at, or that
/// it could not be found.
pub fn with_address(reason: &str, address: Option<std::net::IpAddr>) -> String {
    match address {
        Some(address) => format!("{reason} This device connects from {address}."),
        None => format!("{reason} This device's public address could not be found."),
    }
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

/// Why a connection failed, in the words a person is shown. `keys` names
/// the credentials offered, by
/// position, so a key that was left out is named.
pub fn describe(error: &cordis_core::CordisError, keys: &[String]) -> String {
    use cordis_core::CordisError as E;
    use cordis_core::ssh::KeyError;
    match error {
        E::Cancelled => "Cancelled.".into(),
        E::TimedOut { millis } => format!("Timed out after {millis}ms."),
        E::Unreachable { cause, .. } => format!("Could not reach the host. {cause}"),
        // The server's own notice says why, and whether to wait.
        E::TurnedAway { said: Some(said), .. } => {
            format!("The server turned the connection away: {said}")
        }
        E::TurnedAway { said: None, .. } => {
            "The server turned the connection away before the handshake.".into()
        }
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
pub fn refused(error: &cordis_core::CordisError) -> bool {
    use cordis_core::CordisError as E;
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

/// Authenticate to…, for a host whose profile asks before it logs in.
pub fn authenticate(name: &str, detail: String) -> Dialog {
    Dialog::confirm(
        format!("Authenticate to {name}?"),
        Some(detail),
        "Authenticate",
        crate::dialog::Role::Confirm,
        Vec::new(),
    )
}

/// What a device may answer for itself, without asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Saved {
    /// The account password it has.
    Password,
    /// A one-time code: the prompt is the very one its seed is kept for.
    Code,
}

/// Which saved answer fills `prompt`, if any (`AuthenticationCoordinator`):
/// the account password, when there is one and that is what is asked; or
/// a code, for the exact prompt `code_prompt` names, hidden and alone in
/// its round. Anything else is the person's to answer.
pub fn saved_for(
    prompt: &Prompt,
    alone: bool,
    has_password: bool,
    code_prompt: Option<&str>,
) -> Option<Saved> {
    if has_password && is_account_password(prompt) {
        return Some(Saved::Password);
    }
    // Trimmed before they are compared: a server's `Verification code: `
    // is the profile's `Verification code:`.
    let wanted = code_prompt?;
    (alone && !prompt.echo && prompt.text.trim() == wanted.trim()).then_some(Saved::Code)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The question says why before it opens System Settings, and a no
    /// is the way out.
    #[test]
    fn remote_login_is_asked_with_its_reason_and_opens_its_settings() {
        let question = remote_login();
        assert_eq!(question.cancel_action(), Some(0));
        assert_eq!(question.actions[1].title, "Open Settings");
        let said = question.message.unwrap();
        assert!(said.contains("sandbox") && said.contains("Remote Login"));
        assert!(said.contains("password you log in to this Mac with"));
        assert!(REMOTE_LOGIN_SETTINGS.starts_with("x-apple.systempreferences:"));
        assert!(REMOTE_LOGIN_SETTINGS.ends_with("Services_RemoteLogin"));
    }

    #[test]
    fn a_saved_answer_fills_only_what_it_is_for() {
        let password = Prompt { text: "Password: ".into(), echo: false };
        let code = Prompt { text: "Verification code: ".into(), echo: false };
        assert_eq!(saved_for(&password, true, true, None), Some(Saved::Password));
        assert_eq!(saved_for(&password, true, false, None), None);
        let wanted = Some("Verification code:");
        assert_eq!(saved_for(&code, true, true, wanted), Some(Saved::Code));
        assert_eq!(saved_for(&code, false, true, wanted), None, "alone in its round");
        assert_eq!(saved_for(&code, true, true, Some("Token:")), None);
        let shown = Prompt { echo: true, ..code };
        assert_eq!(saved_for(&shown, true, true, wanted), None);
    }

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
        assert_eq!(dialog.fields.len(), 1);
        let reply = |given: &str| crate::dialog::Reply::new(1, vec![given.into()]);
        let key = "SHA256:jS2Uw2Pj+LpBg7nf95M4x4P9lwUcS62ylTbhzR4IJKs";
        assert!(!published_differs(&reply(""), key));
        assert!(!published_differs(&reply("jS2Uw2Pj+LpBg7nf95M4x4P9lwUcS62ylTbhzR4IJKs"), key));
        assert!(published_differs(&reply("SHA256:somebodyElse"), key));
    }

    #[test]
    fn a_round_is_titled_by_the_host_and_each_prompt_is_in_its_field() {
        let dialog = prompts(
            "lab",
            &[prompt("Password: ", false), prompt("Verification code:", false)],
            "Password: ",
            None,
            None,
        );
        assert_eq!(dialog.title, "lab");
        assert_eq!(dialog.fields[0], Field::new("Password", FieldKind::Password));
        assert_eq!(dialog.fields[1], Field::new("Verification code", FieldKind::Code));
        // An instruction that only repeats a field says nothing.
        assert_eq!(dialog.message, None);
        let code = prompts("lab", &[prompt("Verification code: ", false)], "", None, None);
        assert_eq!(code.fields, vec![Field::new("Verification code", FieldKind::Code)]);
        assert_eq!(code.message, None);
        // The account password reads as one, whatever the server called it.
        let named = prompts("lab", &[prompt("ada@lab's password: ", false)], "", None, None);
        assert_eq!(named.fields, vec![Field::new("Password", FieldKind::Password)]);
        let told = prompts("lab", &[], "Use your key", None, None);
        assert_eq!(told.message.as_deref(), Some("Use your key"));
        let notice = prompts("lab", &[prompt("Code:", true)], "Use your key", Some("Again."), None);
        assert_eq!(notice.message.as_deref(), Some("Again."));
        assert_eq!(notice.fields, vec![Field::new("Code", FieldKind::Text)]);
        // This Mac's password is said to be the Mac's own, over a password
        // field only.
        let mac = this_mac_password("ada");
        let asked = prompts("This Mac", &[prompt("Password:", false)], "", None, Some(&mac));
        assert_eq!(
            asked.message.as_deref(),
            Some("The password you log in to this Mac with, as ada.")
        );
        let code =
            prompts("This Mac", &[prompt("Verification code:", false)], "", None, Some(&mac));
        assert_eq!(code.message, None);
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
        use cordis_core::ssh::KeyError;
        use cordis_core::{CordisError, SkippedKey};
        let failed = CordisError::AuthenticationFailed {
            remaining: vec!["publickey".into(), "password".into()],
            skipped: vec![SkippedKey { position: 0, fingerprint: None, problem: KeyError::Locked }],
        };
        assert_eq!(
            describe(&failed, &["id_ed25519".into()]),
            "Authentication failed. The server accepts: publickey, password. id_ed25519 was not used: it needs a passphrase that was not given."
        );
        assert!(refused(&failed));
        let gone = CordisError::Unreachable { endpoint: "h:22".into(), cause: "refused".into() };
        assert_eq!(describe(&gone, &[]), "Could not reach the host. refused");
        assert!(!refused(&gone));
        let closed = CordisError::TurnedAway {
            endpoint: "h:22".into(),
            said: Some("Access to the system has been closed.".into()),
        };
        assert_eq!(
            describe(&closed, &[]),
            "The server turned the connection away: Access to the system has been closed."
        );
        assert!(!refused(&closed));
    }

    #[test]
    fn a_changed_key_shows_both_and_replacing_is_the_verb() {
        let asked = key_changed("lab", 2222, "ssh-ed25519", "SHA256:was", "SHA256:now");
        assert_eq!(asked.title, "lab:2222’s Key Changed");
        assert_eq!(asked.message.as_deref(), Some("Was SHA256:was\nNow ssh-ed25519 SHA256:now"));
        assert_eq!(asked.actions[1].title, "Replace");
        assert_eq!(asked.actions[1].role, crate::dialog::Role::Destructive);
    }

    #[test]
    fn a_failure_closes_a_tab_that_never_showed_a_screen() {
        assert_eq!(could_not_connect("h", "refused", false, false).actions[0].title, "Close");
        assert_eq!(could_not_connect("h", "refused", true, false).actions[0].title, "Not Now");
        let titles = |dialog: Dialog| -> Vec<String> {
            dialog.actions.into_iter().map(|action| action.title).collect()
        };
        assert_eq!(
            titles(could_not_connect("h", "r", true, true)),
            ["Not Now", MY_ADDRESS, "Retry"]
        );
        let turned = cordis_core::CordisError::TurnedAway { endpoint: "h:22".into(), said: None };
        assert!(by_source(&turned));
        let found = with_address("Refused.", Some([203, 0, 113, 4].into()));
        assert_eq!(found, "Refused. This device connects from 203.0.113.4.");
        assert_eq!(lost("localhost", "", true).actions[1].title, "Restart");
    }

    #[test]
    fn a_banner_with_a_link_asks_to_open_it() {
        let banner = "# Tailscale SSH requires an additional check.\n# To authenticate, visit: https://login.tailscale.com/a/l2b3c4d5e6.\n";
        assert_eq!(
            sign_in_link(banner).as_deref(),
            Some("https://login.tailscale.com/a/l2b3c4d5e6")
        );
        assert_eq!(sign_in_link("Authorized users only."), None);
        assert_eq!(sign_in_link("see http://plain.example/"), None);
    }
}
