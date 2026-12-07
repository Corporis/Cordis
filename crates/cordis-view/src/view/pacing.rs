//! When the session's changes are drawn: at most once a frame.
//!
//! Output arrives faster than a display shows it. Drawing every change would
//! wait for a drawable each time, and a loop that always finds another change
//! never gives the window's thread back — so nothing else on it is drawn, and
//! no key or click is heard, until the output stops.

use std::sync::Arc;
use std::time::Duration;

use cordis_core::TerminalSession;
use gpui::{AnyWindowHandle, AppContext as _, AsyncApp, Context, Task, Window};
use tokio::sync::oneshot;

use super::{TerminalEvent, TerminalView};

/// How long a change waits where no frame comes: the view or its window is
/// not on screen, or the display stopped asking for frames.
const UNSHOWN: Duration = Duration::from_millis(100);

/// How long after the compositor had no room for a frame it is drawn again.
/// Not the next frame: asking a compositor that has none may block.
const SKIPPED: Duration = Duration::from_millis(250);

impl TerminalView {
    /// Redraws on every change of the session, and says when it stopped.
    pub(super) fn watch(session: Arc<TerminalSession>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            // The first change is drawn at once; what comes while a frame is
            // shown is one more.
            while session.changed().await {
                let woken = this.update(cx, |view, cx| {
                    view.wake(cx);
                    view.window.filter(|_| view.layer.shown())
                });
                let Ok(window) = woken else { return };
                next_frame(window, cx).await;
            }
            let ending = session.ending();
            // The view may be gone already; then nobody is left to tell.
            let _ = this.update(cx, |view, cx| {
                // Output that came with the end is still to be drawn.
                view.wake(cx);
                cx.emit(TerminalEvent::Ended(ending));
            });
        })
    }

    /// Remembers the window the view is drawn in, and draws what was missed
    /// when that window comes back from being covered, minimized or hidden.
    pub(super) fn follow_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = window.window_handle();
        if self.window == Some(handle) {
            return;
        }
        self.window = Some(handle);
        self._visibility =
            Some(cx.observe_window_visibility(window, |_view, visibility, _, cx| {
                #[cfg(windows)]
                {
                    if !visibility.is_visible() {
                        _view.layer.hide();
                    }
                    _view.full_redraw = true;
                }
                #[cfg(not(windows))]
                let _ = visibility;
                cx.notify();
            }));
    }

    /// The compositor took no frame: the view is laid out again shortly,
    /// which draws what is owed.
    pub(super) fn retry_skipped(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        if let Some(error) = self.lost_surface.take()
            && self.layer.shown()
            && !self.retry.may_recover(self.grid.pixels, self.grid.scale)
        {
            self.skipped = false;
            self.surface_failed(&error, cx);
        }
        if !std::mem::take(&mut self.skipped) || self.retrying {
            return;
        }
        self.retrying = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SKIPPED).await;
            let _ = this.update(cx, |view, cx| {
                view.retrying = false;
                cx.notify();
            });
        })
        .detach();
    }
}

/// Waits for `window`'s next frame, or where none is coming for [`UNSHOWN`].
async fn next_frame(window: Option<AnyWindowHandle>, cx: &mut AsyncApp) {
    let (shown, frame) = oneshot::channel();
    let coming = window.is_some_and(|window| {
        let asked = cx.update_window(window, |_, window, _| {
            // A window off screen keeps every callback until it returns.
            let visible = window.is_visible();
            if visible {
                window.on_next_frame(move |_, _| {
                    let _ = shown.send(());
                });
            }
            visible
        });
        asked.unwrap_or(false)
    });
    let timeout = cx.background_executor().timer(UNSHOWN);
    if !coming {
        return timeout.await;
    }
    tokio::select! {
        _ = frame => {}
        () = timeout => {}
    }
}
