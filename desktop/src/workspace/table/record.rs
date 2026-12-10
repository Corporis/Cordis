//! One terminal as the window keeps it: the host it runs on, where it is
//! in its life, its session and view while it has them, what its chip is
//! called, how it reached its host, its history, and what was said about
//! it once. Made and dropped only by [`super::Terminals`].

use cordis_desktop_core::hosts::Host;

use crate::hosting::Stage;
use crate::pane::Pane;
use crate::workspace::session_history::HistoryRecord;

pub(crate) struct Terminal {
    /// The host it runs on: given when it is made, never changed.
    pub(super) host: String,
    /// Where it is in its life; `None` until it first dials. An ended one
    /// stays, as on a Mac, with the last screen.
    pub(super) stage: Option<Stage>,
    /// Its session and the view of it, while one is attached or its last
    /// screen is kept.
    pub(super) live: Option<Pane>,
    /// Whether it was on screen when the window last left its host: the
    /// one to return to. At most one per host.
    pub(super) last_shown: bool,
    /// What its chip is called.
    pub(crate) names: Names,
    /// How it reached its host.
    pub(crate) reach: Reach,
    /// Its tab's history entry, once it has one.
    pub(crate) history: Option<HistoryRecord>,
    /// Problems said once for this terminal, not on every frame.
    pub(crate) told: Told,
    /// Plugin states kept with it in history, given to its plugins as they attach.
    pub(crate) plugin_states: Vec<(String, Vec<u8>)>,
    /// What its program asked of a person who was not watching, and the
    /// work it says it is doing.
    pub(crate) attention: Attention,
    /// Run in the shell's place until a session first attaches — a
    /// Shortcut's Run Command — and then let go, so a reconnect brings back
    /// the shell. A login retried still runs it.
    pub(crate) command: Option<String>,
    /// What its latest remote shell was started with as
    /// `shell_tty::MARKER`: how that shell's tty is found.
    pub(crate) marker: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Attention {
    /// It asked while nobody watched, and has not been seen since: its
    /// chip says so, and further bells are not notified again.
    pub(crate) waiting: bool,
    pub(crate) progress: Option<cordis_core::terminal::Progress>,
    /// Files pasted here on their way to the far side: the percent sent.
    pub(crate) sending: Option<u8>,
}

impl Terminal {
    pub(super) fn new(host: String, serial: String) -> Self {
        Self {
            host,
            stage: None,
            live: None,
            last_shown: false,
            names: Names { serial, pinned: None, title: None },
            reach: Reach::default(),
            history: None,
            told: Told::default(),
            plugin_states: Vec::new(),
            attention: Attention::default(),
            command: None,
            marker: None,
        }
    }

    /// Ends its session, if it has one. The view, and its surface, go with it.
    pub(crate) fn close(self) {
        if let Some(pane) = self.live {
            pane.close();
        }
    }
}

/// What a terminal's chip is called.
pub(crate) struct Names {
    /// `Terminal N`, numbered as terminals open.
    pub(crate) serial: String,
    /// The name Rename Terminal gave. While set, activity does not change the chip.
    pub(crate) pinned: Option<String>,
    /// The chip's title, worked out with the other terminals on its host
    /// so twins are numbered.
    pub(crate) title: Option<String>,
}

/// How a terminal reached its host.
#[derive(Default)]
pub(crate) struct Reach {
    /// How the connection reached the host, when that was not the host's
    /// own address (`connect::route_label`).
    pub(crate) route: Option<String>,
    /// The host as this terminal last dialled it: what a lease is lent
    /// against and a Reconnect is checked against.
    pub(crate) dialled: Option<Host>,
    /// Which of the host's addresses it reached, when it lists several:
    /// tried first when it reconnects, so a login node's tmux is found
    /// again.
    pub(crate) node: Option<String>,
    /// The address its name led to: dialled first when it reconnects, for
    /// the same reason, behind a name with several machines.
    pub(crate) pin: Option<crate::connect::Pin>,
}

impl Reach {
    /// Whether `host`, as the library has it now, is the host this terminal
    /// dialled. One never dialled matches: there is nothing to differ from.
    pub(crate) fn dialled_as(&self, host: &Host) -> bool {
        self.dialled.as_ref().is_none_or(|dialled| same_connection(dialled, host))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Told {
    /// Its history archive stopped being written.
    pub(crate) history: bool,
    /// Its drawing surface could not be made.
    pub(crate) surface: bool,
}

/// Two versions of a host that reach the same account the same way: only
/// the name it is shown by may differ. Needs no library record and no
/// history, so a host with neither is still compared.
fn same_connection(a: &Host, b: &Host) -> bool {
    Host { label: String::new(), ..a.clone() } == Host { label: String::new(), ..b.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote() -> Host {
        Host {
            id: "R".into(),
            label: "lab".into(),
            hostname: "lab.example.org".into(),
            username: "ada".into(),
            ..Host::local()
        }
    }

    /// A host with no library profile (and so no history target) still
    /// matches itself: its terminals lend their lease and reconnect.
    #[test]
    fn a_terminal_matches_the_host_it_dialled_without_a_profile() {
        let reach = Reach { dialled: Some(remote()), ..Reach::default() };
        assert!(reach.dialled_as(&remote()));
        let renamed = Host { label: "renamed".into(), ..remote() };
        assert!(reach.dialled_as(&renamed));
        let moved = Host { port: 2222, ..remote() };
        assert!(!reach.dialled_as(&moved));
        assert!(Reach::default().dialled_as(&moved));
    }
}
