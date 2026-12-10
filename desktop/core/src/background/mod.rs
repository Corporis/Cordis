//! What a phone keeps running once the app leaves the screen.
//!
//! A phone suspends an app it is not showing. Two things are kept running
//! anyway, each as the system's continued work (iOS 26's
//! `BGContinuedProcessingTask`, which the system shows as a Live Activity
//! with Stop): files being copied or removed ([`InFlight`]), and the
//! sessions a person asked to keep for a while ([`Keep`]). The Apple
//! services run the system's task; this decides when there is one, what it
//! says, how far it is, and what its end stops. A connection lost to the
//! time away reconnects on the return without asking ([`Away`]).

mod away;
mod in_flight;

use std::sync::Arc;
use std::time::{Duration, Instant};

use cordis_plugin::text::byte_count;
use serde::Serialize;

use crate::dialog::{Action, Dialog, Reply};

pub use away::{Away, RETURN_GRACE};
pub use in_flight::{Direction, InFlight, Moving, PART, Tracked};

/// How long Keep in Background can keep the sessions, in minutes.
pub const KEEP_MINUTES: [u64; 3] = [15, 30, 60];

/// The two kinds of continued work, one system task each at most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Files being copied or removed.
    Transfer,
    /// Sessions kept for a while.
    Keep,
}

impl Kind {
    /// The kind the Apple services name `name`.
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "transfer" => Some(Self::Transfer),
            "keep" => Some(Self::Keep),
            _ => None,
        }
    }
}

/// One system task as it should stand: what it says and how far it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Work {
    pub kind: Kind,
    pub title: String,
    pub subtitle: String,
    pub done: u64,
    pub total: u64,
}

/// Sessions kept running for a while, from when the person asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keep {
    since: Instant,
    length: Duration,
}

impl Keep {
    pub fn new(now: Instant, minutes: u64) -> Self {
        Self { since: now, length: Duration::from_secs(minutes * 60) }
    }

    pub fn over(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.since) >= self.length
    }

    /// Its system task: elapsed of total seconds, titled by the hosts kept.
    fn work(&self, now: Instant, hosts: &[String]) -> Work {
        let elapsed = now.saturating_duration_since(self.since).min(self.length);
        let left = (self.length - elapsed).as_secs().div_ceil(60);
        Work {
            kind: Kind::Keep,
            title: format!("Keeping {}", named(hosts)),
            subtitle: format!("{left} min left"),
            done: elapsed.as_secs(),
            total: self.length.as_secs(),
        }
    }
}

/// `hosts` as a title names them: one, two, or the first and how many more.
fn named(hosts: &[String]) -> String {
    match hosts {
        [] => "Sessions".to_owned(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [one, rest @ ..] => format!("{one} and {} More", rest.len()),
    }
}

/// The work running as its system task: what it does, and how far through.
fn transfer_work(moving: &Moving) -> Work {
    let count = moving.count();
    let things = if count == 1 { "Item".to_owned() } else { format!("{count} Items") };
    let verb = match (moving.down, moving.up, moving.removals) {
        (_, 0, 0) => "Downloading",
        (0, _, 0) => "Uploading",
        (0, 0, _) => "Removing",
        _ => "Transferring",
    };
    let subtitle = if moving.down + moving.up == 0 {
        String::new()
    } else if moving.of_bytes > moving.bytes {
        format!("{} of {}", byte_count(moving.bytes), byte_count(moving.of_bytes))
    } else {
        byte_count(moving.bytes)
    };
    Work {
        kind: Kind::Transfer,
        title: format!("{verb} {things}"),
        subtitle,
        done: moving.parts,
        total: count as u64 * PART,
    }
}

/// Keep in Background's question: how long, or Cancel.
pub fn keep_question() -> Dialog {
    let mut actions: Vec<Action> =
        KEEP_MINUTES.iter().map(|minutes| Action::confirm(&for_minutes(*minutes))).collect();
    actions.push(Action::cancel("Cancel"));
    Dialog::new("Keep in Background", None, Vec::new(), actions)
}

/// The minutes `reply` to [`keep_question`] chose; `None` is Cancel.
pub fn keep_minutes(reply: &Reply) -> Option<u64> {
    KEEP_MINUTES.get(reply.action).copied()
}

fn for_minutes(minutes: u64) -> String {
    match minutes {
        60 => "1 Hour".to_owned(),
        minutes => format!("{minutes} Minutes"),
    }
}

/// Everything continued work turns on, kept by the window.
#[derive(Default)]
pub struct Background {
    pub in_flight: Arc<InFlight>,
    keep: Option<Keep>,
    pub away: Away,
    /// The work last handed to the Apple services.
    sent: Vec<Work>,
    /// A timer is telling the system how the work goes.
    pub reporting: bool,
}

impl Background {
    pub fn keeping(&self) -> bool {
        self.keep.is_some()
    }

    /// Keeps the sessions for `minutes` from `now`, replacing any keep.
    pub fn keep_for(&mut self, now: Instant, minutes: u64) {
        self.keep = Some(Keep::new(now, minutes));
    }

    pub fn stop_keeping(&mut self) {
        self.keep = None;
    }

    /// The system tasks wanted at `now`, with `hosts` the hosts that have
    /// a live session. A keep ends at its deadline, and once no session is
    /// live; the copies in flight are their own.
    pub fn wanted(&mut self, now: Instant, hosts: &[String]) -> Vec<Work> {
        if self.keep.is_some_and(|keep| keep.over(now)) || hosts.is_empty() {
            self.keep = None;
        }
        let transfers = self.in_flight.moving().map(|moving| transfer_work(&moving));
        let keep = self.keep.map(|keep| keep.work(now, hosts));
        transfers.into_iter().chain(keep).collect()
    }

    /// `wanted`, when the Apple services need to hear it: when a kind of
    /// work starts or ends, and, with `progress`, while anything is wanted
    /// — its progress moves, and a task that reports none is ended as
    /// stalled. Once nothing is wanted, the end is said once.
    pub fn to_send(&mut self, wanted: Vec<Work>, progress: bool) -> Option<Vec<Work>> {
        let kinds = |work: &[Work]| work.iter().map(|work| work.kind).collect::<Vec<_>>();
        let same = kinds(&wanted) == kinds(&self.sent);
        if same && (wanted.is_empty() || !progress) {
            return None;
        }
        self.sent = wanted.clone();
        Some(wanted)
    }

    /// The system ended `kinds` — it expired them, or the person pressed
    /// Stop: the copies are stopped, as their own Stop would, and the keep
    /// is over. Nothing is submitted again until there is new work.
    pub fn ended(&mut self, kinds: &[Kind]) {
        for kind in kinds {
            match kind {
                Kind::Transfer => self.in_flight.stop_all(),
                Kind::Keep => self.keep = None,
            }
        }
        self.sent.retain(|work| !kinds.contains(&work.kind));
    }
}

#[cfg(test)]
mod tests {
    use cordis_plugin::Transfer;

    use super::*;

    fn hosts(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn nothing_running_wants_nothing_and_says_nothing() {
        let mut background = Background::default();
        let wanted = background.wanted(Instant::now(), &hosts(&["lumi"]));
        assert!(wanted.is_empty());
        assert_eq!(background.to_send(wanted, true), None);
    }

    #[test]
    fn a_keep_reports_elapsed_of_total_and_ends_at_its_deadline() {
        let start = Instant::now();
        let mut background = Background::default();
        background.keep_for(start, 15);
        let at = start + Duration::from_secs(5 * 60 + 10);
        let wanted = background.wanted(at, &hosts(&["lumi"]));
        assert_eq!(
            wanted,
            [Work {
                kind: Kind::Keep,
                title: "Keeping lumi".into(),
                subtitle: "10 min left".into(),
                done: 310,
                total: 900
            }]
        );
        assert!(background.to_send(wanted.clone(), false).is_some());
        // The same kinds again: only the timer's progress is said.
        assert_eq!(background.to_send(wanted.clone(), false), None);
        assert!(background.to_send(wanted, true).is_some());
        let over = background.wanted(start + Duration::from_secs(15 * 60), &hosts(&["lumi"]));
        assert!(over.is_empty() && !background.keeping());
        // The end is said once, then nothing more.
        assert_eq!(background.to_send(over, false), Some(Vec::new()));
        let after = background.wanted(start + Duration::from_secs(16 * 60), &hosts(&["lumi"]));
        assert_eq!(background.to_send(after, true), None);
    }

    #[test]
    fn a_keep_ends_when_no_session_is_live() {
        let start = Instant::now();
        let mut background = Background::default();
        background.keep_for(start, 30);
        assert!(background.wanted(start, &[]).is_empty());
        assert!(!background.keeping());
    }

    #[test]
    fn stop_or_expiry_ends_the_keep() {
        let start = Instant::now();
        let mut background = Background::default();
        background.keep_for(start, 60);
        let wanted = background.wanted(start, &hosts(&["a", "b", "c"]));
        assert_eq!(wanted[0].title, "Keeping a and 2 More");
        background.to_send(wanted, true);
        background.ended(&[Kind::Keep]);
        assert!(!background.keeping());
        assert!(background.wanted(start, &hosts(&["a"])).is_empty());
        // The system already ended it: nothing to end again.
        assert_eq!(background.to_send(Vec::new(), true), None);
    }

    #[test]
    fn copies_are_one_task_and_its_end_stops_them_all() {
        let mut background = Background::default();
        let down = Arc::new(Transfer::new());
        down.expect(2_000_000);
        down.advance(500_000);
        let removal = Arc::new(Transfer::new());
        let _down = background.in_flight.track(&down, Direction::Down);
        let _removal = background.in_flight.track(&removal, Direction::Remove);
        let wanted = background.wanted(Instant::now(), &[]);
        assert_eq!(
            wanted,
            [Work {
                kind: Kind::Transfer,
                title: "Transferring 2 Items".into(),
                subtitle: "500 KB of 2 MB".into(),
                done: 250,
                total: 2_000
            }]
        );
        background.to_send(wanted, false);
        background.ended(&[Kind::Transfer]);
        assert!(down.is_stopped() && removal.is_stopped());
        // Stopped copies are not work, though they have not ended yet.
        assert!(background.wanted(Instant::now(), &[]).is_empty());
    }

    #[test]
    fn a_single_copy_says_which_way_it_goes() {
        let moving = Moving { up: 1, bytes: 1_500, of_bytes: 0, ..Moving::default() };
        let work = transfer_work(&moving);
        assert_eq!((work.title.as_str(), work.subtitle.as_str()), ("Uploading Item", "1.5 KB"));
        let removing = Moving { removals: 3, ..Moving::default() };
        assert_eq!(transfer_work(&removing).title, "Removing 3 Items");
        assert_eq!(transfer_work(&removing).subtitle, "");
    }

    #[test]
    fn the_question_offers_each_length_then_cancel() {
        let question = keep_question();
        let titles: Vec<&str> =
            question.actions.iter().map(|action| action.title.as_str()).collect();
        assert_eq!(titles, ["15 Minutes", "30 Minutes", "1 Hour", "Cancel"]);
        assert_eq!(keep_minutes(&Reply::new(2, Vec::new())), Some(60));
        assert_eq!(keep_minutes(&Reply::new(3, Vec::new())), None);
        assert!(!question.affirms(&Reply::new(3, Vec::new())));
    }

    #[test]
    fn a_kind_is_known_by_its_name() {
        assert_eq!(Kind::named("transfer"), Some(Kind::Transfer));
        assert_eq!(Kind::named("keep"), Some(Kind::Keep));
        assert_eq!(Kind::named("other"), None);
        assert_eq!(serde_json::to_value(Kind::Keep).unwrap(), "keep");
    }
}
