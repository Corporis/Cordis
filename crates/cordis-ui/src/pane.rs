//! What a terminal pane shows over itself while it has no session to show,
//! as the session view drew it: a spinner over the last screen while it
//! connects or asks, and the end of the session once its shell is gone.
//! The surface leaves a hole where this is drawn.

use crate::Rect;

/// A pane's own state, when it has one to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneState {
    /// Connecting, or a question of its login is up: the last screen stays,
    /// with a spinner over it.
    Busy,
    /// Its shell exited: the session's end, in place of the screen.
    Ended,
}

/// The side of the square a spinner sits in.
pub const BUSY_SIDE: f32 = 56.0;

/// Where `state` is drawn over a pane whose terminal is `pane`, and so
/// where its surface leaves a hole.
pub fn state_frame(state: PaneState, pane: Rect) -> Rect {
    match state {
        PaneState::Busy => Rect::new(
            pane.x + (pane.width - BUSY_SIDE) / 2.0,
            pane.y + (pane.height - BUSY_SIDE) / 2.0,
            BUSY_SIDE,
            BUSY_SIDE,
        ),
        PaneState::Ended => pane,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spinner_is_centred_and_an_end_takes_the_pane() {
        let pane = Rect::new(10.0, 20.0, 200.0, 100.0);
        let busy = state_frame(PaneState::Busy, pane);
        assert_eq!((busy.x + busy.width / 2.0, busy.y + busy.height / 2.0), (110.0, 70.0));
        assert!(busy.width < pane.width && busy.height < pane.height);
        assert_eq!(state_frame(PaneState::Ended, pane), pane);
    }
}
