//! A navigation stack in motion — the phone's host list and terminal, and
//! Settings' list and page: a push slides the top page in over the one
//! under it, a pop slides it away, and a finger on the leading edge holds
//! it wherever it is. Where it stands is [`Depth`]; this is only the clock.

use std::time::{Duration, Instant};

use tether_ui::phone::Depth;

/// A push or a pop from one end of the stack to the other. What is left of
/// one a finger let go of takes its share of this.
const PUSH: Duration = Duration::from_millis(450);

/// A motion this short is over: a finger let go a hair from either end.
const SHORTEST: f32 = 0.15;

#[derive(Default)]
pub(crate) struct Stack {
    /// Where the last motion set off from, and when — from its first frame
    /// drawn, so a slow first frame does not eat the motion. It always heads
    /// for the page shown, so a page changed mid-way turns it around.
    set_off: Option<(Depth, Option<Instant>)>,
    /// A finger on the edge, holding the stack.
    finger: Option<Depth>,
}

impl Stack {
    /// Where the stack stands at `now`, heading for `to`.
    pub(crate) fn depth(&self, to: Depth, now: Instant) -> Depth {
        if let Some(finger) = self.finger {
            return finger;
        }
        let Some((from, since)) = self.set_off else { return to };
        let Some(since) = since else { return from };
        let distance = (to.value() - from.value()).abs().max(SHORTEST);
        let elapsed = now.saturating_duration_since(since).as_secs_f32();
        Depth::between(from, to, elapsed / (PUSH.as_secs_f32() * distance))
    }

    /// Whether frames are still wanted: a motion under way. A finger moves
    /// the stack by its own events.
    pub(crate) fn moving(&self, to: Depth, now: Instant) -> bool {
        self.finger.is_none() && self.depth(to, now) != to
    }

    /// How long until the stack rests on `to`: what an alert waits out
    /// before it comes up, as UIKit holds one back until a push is done.
    pub(crate) fn remaining(&self, to: Depth, now: Instant) -> Duration {
        let Some((from, since)) = self.set_off.filter(|_| self.finger.is_none()) else {
            return Duration::ZERO;
        };
        let distance = (to.value() - from.value()).abs().max(SHORTEST);
        let whole = PUSH.mul_f32(distance);
        match since {
            None => whole,
            Some(since) => whole.saturating_sub(now.saturating_duration_since(since)),
        }
    }

    /// Sets off from wherever the stack stands, heading for `shown`,
    /// toward whatever is shown next.
    pub(crate) fn set_off(&mut self, shown: Depth, now: Instant) {
        let from = self.depth(shown, now);
        self.finger = None;
        self.set_off = Some((from, None));
    }

    /// A frame is being drawn at `now`: a motion waiting for its first
    /// frame starts its clock here.
    pub(crate) fn frame(&mut self, now: Instant) {
        if let Some((_, since @ None)) = &mut self.set_off {
            *since = Some(now);
        }
    }

    /// The finger lifted: from where it held the stack toward whatever is
    /// shown next, or straight there without `motion`.
    pub(crate) fn let_go(&mut self, shown: Depth, motion: bool) {
        if motion {
            self.set_off(shown, Instant::now());
        } else {
            *self = Self::default();
        }
    }

    /// A finger on the edge, `progress` of the way back.
    pub(crate) fn hold(&mut self, progress: f32) {
        self.finger = Some(Depth(1.0 - progress));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LIST: Depth = Depth(0.0);
    const TOP: Depth = Depth(1.0);

    #[test]
    fn a_push_settles_on_the_terminal_and_a_held_pop_finishes_from_the_finger() {
        let start = Instant::now();
        let mut stack = Stack::default();
        assert_eq!(stack.depth(LIST, start), Depth(0.0));
        assert!(!stack.moving(LIST, start));
        stack.set_off(LIST, start);
        assert_eq!(stack.depth(TOP, start + PUSH), LIST, "waits for its first frame");
        assert_eq!(stack.remaining(TOP, start + PUSH), PUSH, "all of it, until then");
        stack.frame(start);
        assert_eq!(stack.remaining(TOP, start + PUSH / 2), PUSH / 2);
        assert_eq!(stack.remaining(TOP, start + PUSH * 2), Duration::ZERO);
        assert!(stack.moving(TOP, start + PUSH / 4));
        assert_eq!(stack.depth(TOP, start + PUSH), Depth(1.0));
        assert!(!stack.moving(TOP, start + PUSH));

        let later = start + PUSH * 2;
        stack.hold(0.6);
        assert!(!stack.moving(TOP, later), "the finger drives it");
        assert!((stack.depth(TOP, later).value() - 0.4).abs() < 1e-6);
        stack.set_off(TOP, later);
        stack.frame(later);
        // What was left — 0.4 of the way — takes 0.4 of a push.
        assert!(stack.moving(LIST, later + PUSH / 4));
        assert_eq!(stack.depth(LIST, later + PUSH * 2 / 5), Depth(0.0));
    }
}
