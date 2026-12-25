//! A GPUI program that is not Cordis, showing a shell on this machine.
//!
//! Two components and no knowledge of what is under them (spec §27):
//! `cordis-core` opens the session, `cordis-view` shows and drives it. The
//! program owns its window, its key bindings and its clipboard; the view
//! asks for neither and tells it what happened.
//!
//! ```text
//! cargo run -p cordis-view --example embed
//! ```

use std::sync::Arc;

use cordis_core::{Local, TerminalSession};
use cordis_view::{ChildSurface, TerminalEvent, TerminalStyle, TerminalView, links};
use gpui::{
    App, Bounds, ClipboardItem, Context, Entity, Focusable, KeyDownEvent, Subscription, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
};

fn main() {
    // A session's pump runs on a Tokio runtime; GPUI runs the window.
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => return quit_with(&format!("runtime: {error}")),
    };
    let session = match runtime.block_on(Local::new().open()) {
        Ok(session) => Arc::new(session),
        Err(error) => return quit_with(&format!("shell: {error}")),
    };
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(800.0), px(500.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        let opened = cx.open_window(options, move |window, cx| {
            cx.new(|cx| Shell::new(session.clone(), window, cx))
        });
        cx.spawn(async move |cx| {
            if let Err(error) = opened.await {
                eprintln!("embed: window: {error}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
    drop(runtime);
}

fn quit_with(problem: &str) {
    eprintln!("embed: {problem}");
    std::process::exit(1);
}

/// The program's one window: a terminal, or why there is none.
struct Shell {
    terminal: Option<Entity<TerminalView>>,
    _events: Option<Subscription>,
}

impl Shell {
    fn new(session: Arc<TerminalSession>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let surface = match ChildSurface::attach(window) {
            Ok(surface) => surface,
            Err(problem) => {
                eprintln!("embed: no terminal here: {problem}");
                return Self { terminal: None, _events: None };
            }
        };
        let style = TerminalStyle::default();
        let terminal = cx.new(|cx| TerminalView::new(session, surface, style, cx));
        let events = cx.subscribe_in(&terminal, window, Self::terminal_event);
        window.focus(&terminal.focus_handle(cx), cx);
        Self { terminal: Some(terminal), _events: Some(events) }
    }

    fn terminal_event(
        &mut self,
        _: &Entity<TerminalView>,
        event: &TerminalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalEvent::TitleChanged(title) => window.set_window_title(title),
            TerminalEvent::Clipboard(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
            }
            TerminalEvent::LinkActivated(link) => {
                if let Some(address) = links::web_address(link) {
                    cx.open_url(address);
                }
            }
            TerminalEvent::SurfaceFailed(problem) => eprintln!("embed: terminal: {problem}"),
            TerminalEvent::Ended(_) => cx.quit(),
            _ => {}
        }
    }

    /// The program's own bindings, ahead of the shell: GPUI's capture phase.
    fn bindings(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(terminal) = &self.terminal else { return };
        let keystroke = &event.keystroke;
        if !keystroke.modifiers.platform {
            return;
        }
        match keystroke.key.as_str() {
            "c" => {
                if let Some(text) = terminal.read(cx).copy() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            "v" => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    terminal.update(cx, |terminal, cx| terminal.paste(text, cx));
                }
            }
            "q" => cx.quit(),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x12141A))
            .capture_key_down(cx.listener(Self::bindings))
            .children(self.terminal.clone())
    }
}
