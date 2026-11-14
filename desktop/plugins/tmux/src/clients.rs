//! `tmux list-clients`, one line per client.
//!
//! The shell's tty is matched however the producer spelled it. A missing
//! tmux is not an empty server, and "no clients" is not a missing server.

pub(crate) const LIST: &str = "tmux list-clients -F '#{client_tty}|#{session_id}'";
pub(crate) const WATCH: &str = "tmux list-clients -F 'c|#{client_tty}|#{session_id}' \\; list-panes -a -F 'p|#{pane_tty}|#{session_id}|#{window_id}|#{pane_id}'";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PaneTarget {
    pub(crate) tty: String,
    pub(crate) session: String,
    pub(crate) window: u32,
    pub(crate) pane: String,
}

pub(crate) fn watch(text: &str) -> (String, Vec<PaneTarget>) {
    let mut clients = String::new();
    let mut panes = Vec::new();
    for line in text.lines() {
        if let Some(client) = line.strip_prefix("c|") {
            clients.push_str(client);
            clients.push('\n');
            continue;
        }
        let mut fields = line.split('|');
        let (Some("p"), Some(tty), Some(session), Some(window), Some(pane), None) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            continue;
        };
        let Some(window) = window.strip_prefix('@').and_then(|id| id.parse::<u32>().ok()) else {
            continue;
        };
        if tty.starts_with("/dev/")
            && crate::commands::is_session_id(session)
            && crate::commands::is_pane_id(pane)
        {
            panes.push(PaneTarget {
                tty: canonical(tty),
                session: session.into(),
                window,
                pane: pane.into(),
            });
        }
    }
    (clients, panes)
}

pub(crate) fn session_for(tty: &str, text: &str) -> Option<String> {
    for line in text.lines() {
        let mut parts = line.splitn(2, '|');
        let Some(client) = parts.next() else { continue };
        let Some(session) = parts.next() else { continue };
        let session = session.trim();
        if session.is_empty() || !same_tty(client.trim(), tty) {
            continue;
        }
        return Some(session.to_owned());
    }
    None
}

/// The one client on `session` in `after` whose tty `before` did not list:
/// the terminal that just attached. Two newcomers name neither.
pub(crate) fn newcomer(before: &str, after: &str, session: &str) -> Option<String> {
    let known = |tty: &str| {
        before.lines().filter_map(|line| line.split_once('|')).any(|(old, _)| same_tty(old, tty))
    };
    let mut found = after
        .lines()
        .filter_map(|line| line.split_once('|'))
        .filter(|(tty, on)| on.trim() == session && !tty.trim().is_empty() && !known(tty))
        .map(|(tty, _)| tty.trim().to_owned());
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// `None` when the server did not answer, so a missing tmux does not look
/// like every client detaching. "no clients" is an empty list.
pub(crate) fn listing(status: Option<i32>, stdout: &[u8], stderr: &[u8]) -> Option<String> {
    let out = String::from_utf8_lossy(stdout);
    let err = String::from_utf8_lossy(stderr);
    if status == Some(0) {
        return Some(out.into_owned());
    }
    if format!("{out}\n{err}").to_ascii_lowercase().contains("no clients") {
        return Some(String::new());
    }
    None
}

/// The server answered and no client is attached. Unknown is not idle:
/// attaching then is how a second client used to cover the one on screen.
pub(crate) fn idle(listing: Option<&str>) -> bool {
    listing.is_some_and(|listing| listing.lines().all(|line| line.trim().is_empty()))
}

/// No tmux server means no client. A missing binary does not: that
/// failure is the command's own complaint.
pub(crate) fn no_server(stdout: &[u8], stderr: &[u8]) -> bool {
    let text = format!("{}\n{}", String::from_utf8_lossy(stdout), String::from_utf8_lossy(stderr));
    text.to_ascii_lowercase().contains("no server running")
}

/// One device, however `ps` or tmux spelled it: the contract's rule, so
/// the host and this plugin agree on what is one terminal.
pub(crate) use tether_plugin::terminal_name::{canonical, same as same_tty};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_that_appeared_on_the_session_is_this_terminal() {
        assert_eq!(newcomer("", "/dev/pts/4|$1\n", "$1").as_deref(), Some("/dev/pts/4"));
        assert_eq!(
            newcomer("/dev/pts/2|$3\n", "/dev/pts/2|$1\n/dev/pts/4|$1\n", "$1").as_deref(),
            Some("/dev/pts/4")
        );
        assert_eq!(newcomer("/dev/pts/2|$1\n", "/dev/pts/2|$1\n", "$1"), None);
        assert_eq!(newcomer("", "/dev/pts/4|$2\n", "$1"), None);
        assert_eq!(newcomer("", "/dev/pts/4|$1\n/dev/pts/5|$1\n", "$1"), None);
    }

    #[test]
    fn a_tty_matches_however_it_was_spelled() {
        assert_eq!(
            session_for("/dev/ttys001", "/dev/ttys001|$2\n/dev/ttys002|$3\n").as_deref(),
            Some("$2")
        );
        assert_eq!(session_for("/dev/ttys001", "ttys001|$9\n").as_deref(), Some("$9"));
        assert_eq!(session_for("/dev/ttys001", "/dev/ttys002|$3\n"), None);
        assert_eq!(canonical("s001"), "ttys001");
        assert_eq!(canonical("/dev/pts/5"), "pts/5");
    }

    #[test]
    fn the_shared_watch_keeps_panes_separate_from_clients_and_rejects_commands() {
        let (clients, panes) =
            watch("c|/dev/ttys001|$2\np|/dev/pts/3|$2|@7|%4\np|/dev/pts/5|$2|@7|%;bad\n");
        assert_eq!(session_for("s001", &clients).as_deref(), Some("$2"));
        assert_eq!(session_for("pts/3", &clients), None);
        assert_eq!(
            panes,
            [PaneTarget {
                tty: "pts/3".into(),
                session: "$2".into(),
                window: 7,
                pane: "%4".into()
            }]
        );
    }
}
