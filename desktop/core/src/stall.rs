//! When the main thread stops answering, and what it was doing then. The
//! main thread beats on a timer; another thread looks at the beats, and a
//! gap longer than [`STALLED_AFTER`] is a stall — a click that waits on
//! it. What the main thread is doing is a label it sets around the work
//! suspected of being slow ([`doing`]); work nobody labelled is "".

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How often the main thread beats.
pub const BEAT_EVERY: Duration = Duration::from_millis(50);

/// A gap between beats longer than this is a stall: long enough to feel.
pub const STALLED_AFTER: Duration = Duration::from_millis(250);

/// How often the beats are looked at.
pub const LOOK_EVERY: Duration = Duration::from_millis(100);

/// A gap this long is a hang: the main thread is not coming back. A
/// deadlock in a system framework has looked like this — a window that
/// never answers again, frozen for days.
pub const HUNG_AFTER: Duration = Duration::from_secs(30);

/// How long the app must be in front, still silent, before a hang ends
/// it. An app behind is napped by the system and its beats come late;
/// brought to the front it answers within a moment, unless it is hung.
pub const HUNG_IN_FRONT: Duration = Duration::from_secs(10);

static DOING: Mutex<&'static str> = Mutex::new("");

/// What the main thread is doing until this is dropped, when what it was
/// doing before comes back.
#[must_use]
pub struct Doing {
    before: &'static str,
}

impl Drop for Doing {
    fn drop(&mut self) {
        set(self.before);
    }
}

/// Labels the main thread's work until the returned guard is dropped.
pub fn doing(label: &'static str) -> Doing {
    let before = current();
    set(label);
    Doing { before }
}

/// The label of what the main thread is doing now.
pub fn current() -> &'static str {
    *DOING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn set(label: &'static str) {
    *DOING.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = label;
}

/// A stall that has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stall {
    /// The gap between the beat before it and the beat after.
    pub lasted: Duration,
    /// What the main thread was doing when the stall was noticed.
    pub doing: &'static str,
}

/// What a look at the beats found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    Quiet,
    /// A stall noticed now, while it lasts: the time to see where.
    Began(&'static str),
    Ended(Stall),
}

/// The watching side: one stall at a time.
#[derive(Debug, Default)]
pub struct Watchdog {
    stalled: Option<(Instant, &'static str)>,
}

impl Watchdog {
    /// `last_beat` is when the main thread last answered; `doing`, what
    /// it is labelled as doing now.
    pub fn look(&mut self, now: Instant, last_beat: Instant, doing: &'static str) -> Look {
        let silent = now.saturating_duration_since(last_beat) > STALLED_AFTER;
        match self.stalled {
            None if silent => {
                self.stalled = Some((last_beat, doing));
                Look::Began(doing)
            }
            Some((before, doing)) if last_beat > before => {
                self.stalled = None;
                Look::Ended(Stall { lasted: last_beat.duration_since(before), doing })
            }
            _ => Look::Quiet,
        }
    }
}

/// The other watch: whether the main thread is hung, rather than slow.
/// A hang is one the person is waiting on — the app has been in front for
/// [`HUNG_IN_FRONT`] without a beat — after at least [`HUNG_AFTER`] of
/// silence. What then is the app's to do: say so and quit, so the person
/// is not left with a window that never answers.
#[derive(Debug, Default)]
pub struct HangWatch {
    /// When the app was first seen in front during this silence.
    front_since: Option<Instant>,
}

impl HangWatch {
    /// `in_front` is asked only once the beats have been silent for
    /// [`HUNG_AFTER`]: whether the app is in front now.
    pub fn hung(
        &mut self,
        now: Instant,
        last_beat: Instant,
        in_front: impl FnOnce() -> bool,
    ) -> bool {
        if now.saturating_duration_since(last_beat) < HUNG_AFTER || !in_front() {
            self.front_since = None;
            return false;
        }
        let since = *self.front_since.get_or_insert(now);
        last_beat < since && now.saturating_duration_since(since) >= HUNG_IN_FRONT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn beats_on_time_are_quiet() {
        let start = Instant::now();
        let mut watchdog = Watchdog::default();
        assert_eq!(watchdog.look(start + ms(100), start + ms(50), ""), Look::Quiet);
        assert_eq!(watchdog.look(start + ms(200), start + ms(150), ""), Look::Quiet);
    }

    #[test]
    fn a_gap_is_noticed_once_and_measured_when_the_beats_return() {
        let start = Instant::now();
        let mut watchdog = Watchdog::default();
        assert_eq!(watchdog.look(start + ms(400), start, "sync"), Look::Began("sync"));
        // Still silent: nothing more until it answers.
        assert_eq!(watchdog.look(start + ms(900), start, "other"), Look::Quiet);
        let ended = watchdog.look(start + ms(2_100), start + ms(2_000), "");
        assert_eq!(ended, Look::Ended(Stall { lasted: ms(2_000), doing: "sync" }));
        assert_eq!(watchdog.look(start + ms(2_200), start + ms(2_150), ""), Look::Quiet);
    }

    #[test]
    fn a_long_silence_is_a_hang_only_once_the_app_has_been_in_front_for_a_while() {
        let start = Instant::now();
        let mut watch = HangWatch::default();
        let silent = start + HUNG_AFTER;
        // Short of the limit, front or not: the question is not even asked.
        assert!(!watch.hung(silent - ms(1), start, || unreachable!()));
        // Behind: napped, not hung.
        assert!(!watch.hung(silent, start, || false));
        // Brought to the front: it has a moment to answer.
        assert!(!watch.hung(silent, start, || true));
        assert!(!watch.hung(silent + HUNG_IN_FRONT - ms(1), start, || true));
        assert!(watch.hung(silent + HUNG_IN_FRONT, start, || true));
    }

    #[test]
    fn a_beat_or_a_trip_behind_starts_the_wait_in_front_again() {
        let start = Instant::now();
        let mut watch = HangWatch::default();
        let silent = start + HUNG_AFTER;
        assert!(!watch.hung(silent, start, || true));
        // Sent behind for a look: the wait in front starts over.
        assert!(!watch.hung(silent + ms(5_000), start, || false));
        assert!(!watch.hung(silent + HUNG_IN_FRONT, start, || true));
        assert!(watch.hung(silent + HUNG_IN_FRONT * 2, start, || true));
        // It answered once it came to the front: slow to wake, not hung.
        let mut woke = HangWatch::default();
        assert!(!woke.hung(silent, start, || true));
        let beat = silent + ms(200);
        assert!(!woke.hung(silent + HUNG_IN_FRONT, beat, || true));
    }

    #[test]
    fn a_label_holds_while_its_guard_lives_and_nests() {
        // The label is process-wide: one test asserts on it.
        assert_eq!(current(), "");
        {
            let _outer = doing("sync");
            assert_eq!(current(), "sync");
            {
                let _inner = doing("history");
                assert_eq!(current(), "history");
            }
            assert_eq!(current(), "sync");
        }
        assert_eq!(current(), "");
    }
}
