//! Told when tmux changes, rather than asking it every second: hooks on
//! the server signal one channel, and a command on the lease waits on it.
//! A switch made in tmux — a key, a click in its own chooser — shows here
//! as soon as tmux has made it. The hooks stay on the server, as
//! `allow-passthrough` does; they signal a channel nobody may be waiting on,
//! which costs tmux nothing. Where they cannot be set, the list is read on
//! the watch's schedule as before.

use std::time::Duration;

use cordis_plugin::{Output, saved_logins};

/// What the hooks signal and the waiting command waits on.
const CHANNEL: &str = "cordis-watch";

/// Each hook's place in its array: beside a person's own, never over them.
const INDEX: u32 = 90;

/// What changes what the panel or a tab's mark shows.
const HOOKS: [&str; 7] = [
    "client-session-changed",
    "client-attached",
    "client-detached",
    "session-window-changed",
    "session-created",
    "session-closed",
    "session-renamed",
];

/// How long the far side waits before it ends the command itself.
const QUIET_AFTER: u64 = 50;

/// How long the lease is given: past [`QUIET_AFTER`], so the far side
/// always ends it first and nothing is left waiting there.
pub(crate) const LONGEST: Duration = Duration::from_secs(QUIET_AFTER + 10);

/// What the timer prints when nothing changed.
const QUIET: &str = "CORDIS-QUIET";

/// tmux gives a new session what the client making it, or attaching to it,
/// has in its environment, for the names in this list; for the rest, what
/// the server was started with, maybe days ago. Its own list has only the
/// first of [`saved_logins`], so they are all added, beside a person's own.
fn carried() -> impl Iterator<Item = String> {
    (INDEX..)
        .zip(saved_logins::VARIABLES)
        .map(|(place, name)| format!("set-option -g 'update-environment[{place}]' {name}"))
}

/// Sets the hooks and what a session is given, then waits on the channel until a hook signals it or
/// [`QUIET_AFTER`] passes. The timer's `sleep` writes nowhere: holding the
/// output open, it would keep the command from returning when woken.
pub(crate) fn command() -> String {
    let settings: Vec<String> = HOOKS
        .iter()
        .map(|hook| format!("set-hook -g '{hook}[{INDEX}]' 'wait-for -S {CHANNEL}'"))
        .chain(carried())
        .collect();
    format!(
        "tmux {} 2>/dev/null; tmux wait-for {CHANNEL} & w=$!; \
         (sleep {QUIET_AFTER} >/dev/null 2>&1; echo {QUIET}; kill $w) 2>/dev/null & t=$!; \
         wait $w; s=$?; kill $t 2>/dev/null; exit $s",
        settings.join(r" \; ")
    )
}

/// What one wait heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    /// A hook fired: read now.
    Changed,
    /// Nothing changed while it waited.
    Quiet,
    /// No server, no tmux, or a lease that failed: wait before asking again.
    Failed,
}

pub(crate) fn heard(output: &Result<Output, String>) -> Heard {
    match output {
        Ok(output) if String::from_utf8_lossy(&output.stdout).contains(QUIET) => Heard::Quiet,
        Ok(output) if output.status == Some(0) => Heard::Changed,
        _ => Heard::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(status: i32, stdout: &str) -> Result<Output, String> {
        Ok(Output { status: Some(status), stdout: stdout.into(), stderr: Vec::new() })
    }

    #[test]
    fn a_wait_is_woken_quiet_or_failed() {
        assert_eq!(heard(&output(0, "")), Heard::Changed);
        // The timer kills the waiting client, which may exit 0 or by signal.
        assert_eq!(heard(&output(0, "CORDIS-QUIET\n")), Heard::Quiet);
        assert_eq!(heard(&output(143, "CORDIS-QUIET\n")), Heard::Quiet);
        assert_eq!(heard(&output(1, "")), Heard::Failed);
        assert_eq!(heard(&Err("lost".into())), Heard::Failed);
    }

    #[test]
    fn every_hook_and_name_has_its_own_place() {
        let command = command();
        for hook in HOOKS {
            assert!(
                command.contains(&format!("'{hook}[90]' 'wait-for -S cordis-watch'")),
                "{hook}"
            );
        }
        for (place, name) in
            (90..).zip(["SSH_ASKPASS", "CORDIS_TERMINAL_ASKPASS", "SSH_ASKPASS_REQUIRE"])
        {
            let given = format!("set-option -g 'update-environment[{place}]' {name}");
            assert!(command.contains(&given), "{given}");
        }
        assert!(command.contains("tmux wait-for cordis-watch &"), "{command}");
        assert!(command.contains("sleep 50 >/dev/null"), "{command}");
        assert!(LONGEST > Duration::from_secs(QUIET_AFTER));
    }
}
