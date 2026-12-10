//! When the app was last away, and whether a connection found gone now is
//! one the time away took.
//!
//! A phone suspends an app it is not keeping: its sockets stop answering,
//! and the far side drops them. The app notices only once it runs again —
//! its next keepalive, or the next write, finds the connection gone — so a
//! drop seen just after the return is the time away's doing, and is
//! reconnected as one that went while away: without asking.

use std::time::{Duration, Instant};

/// How long after a return a lost connection still counts as lost while
/// away: three missed keepalives and the one that finds them missed
/// (`cordis_core`'s thirty seconds, three misses), as an upper bound.
pub const RETURN_GRACE: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Away {
    /// When the app last left the foreground, while it is away.
    left: Option<Instant>,
    /// When it last came back from being away.
    back: Option<Instant>,
}

impl Away {
    /// The app left the foreground at `now`. Leaving again keeps the first time.
    pub fn leaving(self, now: Instant) -> Self {
        Self { left: self.left.or(Some(now)), ..self }
    }

    /// The app is in front again at `now`.
    pub fn returning(self, now: Instant) -> Self {
        match self.left {
            Some(_) => Self { left: None, back: Some(now) },
            None => self,
        }
    }

    /// Whether a connection lost at `now` was lost to the time away: the
    /// app is away, or came back within [`RETURN_GRACE`].
    pub fn took(&self, now: Instant) -> bool {
        self.left.is_some()
            || self.back.is_some_and(|back| now.saturating_duration_since(back) <= RETURN_GRACE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_while_away_or_just_after_is_the_time_aways() {
        let start = Instant::now();
        let away = Away::default();
        assert!(!away.took(start), "never away");
        let away = away.leaving(start);
        assert!(away.took(start + Duration::from_secs(600)));
        let back = start + Duration::from_secs(900);
        let away = away.returning(back);
        assert!(away.took(back + Duration::from_secs(5)));
        assert!(away.took(back + RETURN_GRACE));
        assert!(!away.took(back + RETURN_GRACE + Duration::from_secs(1)));
    }

    #[test]
    fn a_return_without_leaving_changes_nothing() {
        let start = Instant::now();
        let away = Away::default().returning(start);
        assert_eq!(away, Away::default());
    }

    #[test]
    fn leaving_twice_keeps_the_first_time() {
        let start = Instant::now();
        let later = start + Duration::from_secs(5);
        assert_eq!(Away::default().leaving(start).leaving(later), Away::default().leaving(start));
    }
}
