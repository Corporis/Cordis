//! Everything that can go wrong, in one model a consumer matches on.
//!
//! Each component keeps its own precise error — [`DialError`], [`SshError`],
//! [`SessionError`] and the rest say exactly what their operation does. This
//! is the shape they arrive in at the application: a backend's error number
//! is diagnostic context inside `cause`, never the shape a consumer matches
//! on, so switching SSH libraries is not a breaking change (spec §18).
//!
//! [`SshError`]: tether_ssh::SshError

use tether_local::LocalError;
use tether_ssh::SshError;
use tether_tunnel::TunnelError;

use crate::connection::ConnectionError;
use crate::dial::{DialError, SkippedKey};
use crate::session::SessionError;

/// Everything that can go wrong, in our words.
#[derive(Debug, thiserror::Error)]
pub enum TetherError {
    #[error("the person declined to answer")]
    Cancelled,
    #[error("timed out after {millis}ms")]
    TimedOut { millis: u64 },

    #[error("could not reach {endpoint}: {cause}")]
    Unreachable { endpoint: String, cause: String },

    /// The server closed the connection before the handshake — busy,
    /// penalising this address, or closed to logins — with the notice it
    /// sent first, when it sent one. Unlike [`Self::Unreachable`], trying
    /// again at once does not help.
    #[error("{endpoint} turned the connection away{}", said.as_ref().map(|said| format!(": {said}")).unwrap_or_default())]
    TurnedAway { endpoint: String, said: Option<String> },

    /// The application's own trust decision, reported back to it. Not a
    /// failure of the connection: nothing was sent.
    #[error("the host key for {endpoint} was not trusted")]
    HostRejected { endpoint: String },

    /// What the server would still accept, and the keys that were never
    /// offered to it — "your key was not used, and here is why" is often the
    /// whole story of a refused login. `remaining` is empty when nothing was
    /// refused by the server at all: every key given was unusable.
    #[error("authentication failed; the server still wants: {}", .remaining.join(", "))]
    AuthenticationFailed { remaining: Vec<String>, skipped: Vec<SkippedKey> },

    /// The credential was *accepted* and the server wants another factor, but
    /// none was left to offer. Distinct from a rejection, because telling
    /// someone their password was wrong when it was right is its own failure.
    #[error("another factor is needed: {}", .remaining.join(", "))]
    MoreFactorsNeeded { remaining: Vec<String> },

    #[error("no credentials were offered")]
    NothingToOffer,

    /// Neither side would give us a shell. Worded for both, because by this
    /// point a consumer holds a session and does not care whether the shell
    /// it asked for was going to run here or somewhere else.
    #[error("could not open a shell: {cause}")]
    ShellRefused { cause: String },

    /// The system does not let an application do this at all.
    ///
    /// iOS and a local shell is the case it exists for: there is no
    /// `fork`/`exec` outside the sandbox. Distinct from a refusal, because a
    /// refusal is something a person might fix and this is not.
    #[error("this platform does not offer that: {what}")]
    Unsupported { what: String },

    #[error("the connection was lost: {cause}")]
    Disconnected { cause: String },

    #[error("the session has ended")]
    SessionEnded,

    #[error("protocol failure: {cause}")]
    Protocol { cause: String },

    /// The far side is behind a gateway that wants a person to sign in
    /// first: it answered with a redirect or a refusal rather than a
    /// stream. `location` is where it sent the request, when it said.
    /// Trying another route would not help, so none was tried.
    #[error("{host} wants a sign-in first")]
    SignInRequired { host: String, location: Option<String> },

    /// A route could never work as given — an address with the wrong
    /// scheme, a proxy that is not `http://`, a header HTTP cannot carry.
    /// Nothing was dialled.
    #[error("the route cannot be used: {cause}")]
    RouteUnusable { cause: String },

    /// The system's `ssh` did not leave a master behind: it could not
    /// reach the host, was refused, or a question went unanswered.
    /// `cause` is what `ssh` said, in its words.
    #[error("{cause}")]
    OpenSshLogin { cause: String },
}

impl From<LocalError> for TetherError {
    fn from(error: LocalError) -> Self {
        match error {
            LocalError::Unsupported => Self::Unsupported { what: "a local shell".to_owned() },
            LocalError::Ended => Self::SessionEnded,
            // Everything else is "there is no shell, and here is what the
            // system said". The distinction between a terminal that would
            // not open and a program that would not start is diagnostic, not
            // something a consumer branches on (spec §18).
            other => Self::ShellRefused { cause: other.to_string() },
        }
    }
}

impl From<SshError> for TetherError {
    fn from(error: SshError) -> Self {
        match error {
            SshError::Unreachable { endpoint, cause } => Self::Unreachable { endpoint, cause },
            SshError::TurnedAway { endpoint, said } => Self::TurnedAway { endpoint, said },
            SshError::HostRejected { endpoint } => Self::HostRejected { endpoint },
            SshError::Declined => Self::Cancelled,
            SshError::ShellRefused { cause } => Self::ShellRefused { cause },
            SshError::Disconnected { cause } => Self::Disconnected { cause },
            SshError::Protocol { cause } => Self::Protocol { cause },
            // `Dial` names the key a failure like this belongs to; one that
            // arrives here has no position to name it by.
            SshError::Key(problem) => Self::Protocol { cause: problem.to_string() },
            // Serving, not dialling: no session is ever made of it, but the
            // words are kept rather than lost.
            error @ SshError::CannotListen { .. } => Self::Protocol { cause: error.to_string() },
        }
    }
}

impl From<DialError> for TetherError {
    fn from(error: DialError) -> Self {
        match error {
            DialError::Refused { remaining, skipped } => {
                Self::AuthenticationFailed { remaining, skipped }
            }
            // Nothing reached the server to be refused; what went wrong is
            // entirely which keys could not be used, and that is the list.
            DialError::Unusable { skipped } => {
                Self::AuthenticationFailed { remaining: Vec::new(), skipped }
            }
            DialError::MoreFactorsNeeded { remaining } => Self::MoreFactorsNeeded { remaining },
            DialError::NothingToOffer => Self::NothingToOffer,
            DialError::Transport(error) => error.into(),
            DialError::Ssh(error) => error.into(),
        }
    }
}

impl From<TunnelError> for TetherError {
    fn from(error: TunnelError) -> Self {
        if error.needs_authorization()
            && let TunnelError::Refused { host, location, .. } = &error
        {
            return Self::SignInRequired { host: host.clone(), location: location.clone() };
        }
        Self::RouteUnusable { cause: error.to_string() }
    }
}

impl From<SessionError> for TetherError {
    fn from(error: SessionError) -> Self {
        match error {
            SessionError::Ended => Self::SessionEnded,
            SessionError::Failed(cause) => Self::Protocol { cause },
        }
    }
}

/// A second command that could not run is a protocol failure to a consumer;
/// a shell that would not open says so where it is asked for.
impl From<ConnectionError> for TetherError {
    fn from(error: ConnectionError) -> Self {
        Self::Protocol { cause: error.cause }
    }
}
