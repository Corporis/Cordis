//! A window that stopped drawing its chrome while it still hears input.
//!
//! On a Mac GPUI draws only on its display link's updates (Zed v1.28 to
//! v1.30): a frame asked for outside one is skipped. A link that stops
//! calling leaves the tabs, the bars and every popup on their last frame
//! while clicks and keys still change them, and the terminal, its own
//! surface, keeps moving. Only a screen or occlusion change gives the window
//! a new link: minimising and restoring it was the way back. After input a
//! frame is expected; one that does not come while the window is on screen
//! gets the new link here.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{Context, Window};

use super::Desktop;
use crate::platform;

/// How long a frame may take after input before the link is replaced. A
/// healthy link answers within a frame or two; a busy one well inside this.
const FRAME_DUE: Duration = Duration::from_millis(500);

impl Desktop {
    /// Asks for a frame and checks it came. One check at a time, so typing
    /// costs at most one extra frame per [`FRAME_DUE`].
    pub(crate) fn expect_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.frame_expected {
            return;
        }
        self.frame_expected = true;
        let drawn = Rc::new(Cell::new(false));
        let heard = Rc::clone(&drawn);
        window.on_next_frame(move |_, _| heard.set(true));
        window.refresh();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(FRAME_DUE).await;
            let _ = this.update_in(cx, |this, window, _| {
                this.frame_expected = false;
                // Off screen no frame is owed: GPUI stopped the link itself.
                if !drawn.get() && window.is_visible() {
                    platform::restart_frames(window);
                }
            });
        })
        .detach();
    }
}
