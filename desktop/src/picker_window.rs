//! The host picker in a window of its own, over the workspace. A terminal
//! is drawn on a native surface above everything the workspace window
//! paints, so a picker drawn there would be under its text; in a window of
//! its own it is over it, and its glass blurs the terminal behind.
//!
//! The chrome keeps the picker's state and draws it
//! ([`cordis_ui_gpui::host_picker_in_window`]); this only opens, places and
//! closes the window, and closes the picker when the window lets go of the
//! keyboard, as a menu does.

use std::time::Duration;

use cordis_ui::Rect;
use cordis_ui_gpui::ChromeView;
use gpui::{
    AnyWindowHandle, App, Bounds, Context, Entity, FocusHandle, KeyDownEvent, Pixels, Subscription,
    WeakEntity, Window, div, point, prelude::*, px, size,
};

use crate::workspace::Desktop;

/// How long the picker waits, after its window lets go of the keyboard,
/// before it closes: a press on the host cluster toggles it closed itself.
const SETTLE: Duration = Duration::from_millis(150);

/// The open window, and where on the screen it was placed.
pub(crate) struct Shown {
    bounds: Bounds<Pixels>,
    window: Option<AnyWindowHandle>,
}

impl Desktop {
    /// Opens, moves or closes the picker's window to match `frame`, the
    /// picker's place in this window (`None` when it is closed). Called as
    /// the workspace draws; the windows change after the frame.
    pub(crate) fn place_picker(
        &mut self,
        frame: Option<Rect>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let origin = window.bounds().origin;
        let bounds = frame.map(|frame| {
            Bounds::new(
                point(origin.x + px(frame.x), origin.y + px(frame.y)),
                size(px(frame.width), px(frame.height)),
            )
        });
        if self.picker_window.as_ref().map(|shown| shown.bounds) == bounds {
            return;
        }
        let owner = window.window_handle();
        if let Some(old) = self.picker_window.take().and_then(|shown| shown.window) {
            cx.defer(move |cx| close(old, owner, cx));
        }
        let Some(bounds) = bounds else { return };
        self.picker_window = Some(Shown { bounds, window: None });
        let chrome = self.chrome.clone();
        let desktop = cx.weak_entity();
        let display = window.display(cx).map(|display| display.id());
        let glass = crate::theme::current(cx).glass.is_some();
        cx.defer(move |cx| {
            let options = crate::choice_menu::options(bounds, display, true, glass);
            let opened = cx.open_window(options, {
                let desktop = desktop.clone();
                move |window, cx| cx.new(|cx| PickerWindow::new(chrome, desktop, owner, window, cx))
            });
            let Ok(opened) = opened else { return };
            let opened: AnyWindowHandle = opened.into();
            let kept = desktop.update(cx, |this, _| match &mut this.picker_window {
                Some(shown) if shown.bounds == bounds && shown.window.is_none() => {
                    shown.window = Some(opened);
                    true
                }
                _ => false,
            });
            // Closed or moved again before it opened.
            if !matches!(kept, Ok(true)) {
                close(opened, owner, cx);
            }
        });
    }
}

/// Closes the picker's window; the workspace gets the keyboard back when
/// the picker had it.
fn close(picker: AnyWindowHandle, owner: AnyWindowHandle, cx: &mut App) {
    let had_keyboard = picker.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false);
    let _ = picker.update(cx, |_, window, _| window.remove_window());
    if had_keyboard {
        let _ = owner.update(cx, |_, window, _| window.activate_window());
    }
}

struct PickerWindow {
    chrome: Entity<ChromeView>,
    desktop: WeakEntity<Desktop>,
    owner: AnyWindowHandle,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl PickerWindow {
    fn new(
        chrome: Entity<ChromeView>,
        desktop: WeakEntity<Desktop>,
        owner: AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The search takes the keyboard, as it does when the picker opens.
        let focus = chrome.read(cx).host_picker_focus(cx).unwrap_or_else(|| cx.focus_handle());
        window.focus(&focus, cx);
        if crate::theme::current(cx).glass.is_some() {
            let radius = crate::theme::current(cx).chrome.radius.popover;
            crate::platform::round_corners(window, radius);
        }
        let subscriptions = [
            cx.observe(&chrome, |_, _, cx| cx.notify()),
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.settle(cx);
                }
            }),
        ];
        Self { chrome, desktop, owner, focus, _subscriptions: subscriptions }
    }

    /// The window let go of the keyboard: unless it has it again a moment
    /// later, the picker closes unanswered.
    fn settle(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !window.is_window_active() {
                    this.chrome.update(cx, |chrome, cx| chrome.close_host_picker(cx));
                }
            });
        })
        .detach();
    }

    /// A key the search did not take: a host's shortcut picks that host,
    /// in the workspace the picker belongs to.
    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let desktop = self.desktop.clone();
        let keystroke = event.keystroke.clone();
        let taken = self.owner.update(cx, |_, window, cx| {
            desktop.update(cx, |this, cx| this.picker_shortcut(&keystroke, window, cx))
        });
        if matches!(taken, Ok(Ok(true))) {
            cx.stop_propagation();
        }
    }
}

impl Render for PickerWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key(event, cx)))
            .child(cordis_ui_gpui::host_picker_in_window(&self.chrome, cx))
    }
}
