//! The terminal view on an iPhone: the same `TerminalView` the desktop
//! shows, over a shell in this process that echoes what is typed. It runs
//! on a Mac too, which is how the gate builds it.
//!
//! ```text
//! cargo run -p cordis-view --example phone
//! IPHONEOS_DEPLOYMENT_TARGET=15.0 cargo build -p cordis-view \
//!     --example phone --target aarch64-apple-ios-sim
//! ```

use std::sync::Arc;

use cordis_core::terminal::{Options, ScreenSize};
use cordis_core::{Output, Producer, ProducerError, TerminalSession};
use cordis_view::{ChildSurface, TerminalEvent, TerminalStyle, TerminalView};
use gpui::{App, Context, Entity, Focusable, Window, WindowOptions, div, prelude::*, rgb};

const PROMPT: &[u8] = b"\r\n\x1b[32mphone\x1b[0m $ ";

fn main() {
    // A session's pump runs on a Tokio runtime; GPUI runs the window. The
    // runtime lives as long as the process: on an iPhone the run loop
    // never returns.
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => Box::leak(Box::new(runtime)),
        Err(error) => return eprintln!("phone: runtime: {error}"),
    };
    let session = {
        let _entered = runtime.enter();
        Arc::new(TerminalSession::start(Echo::new(), ScreenSize::new(40, 20), Options::default()))
    };
    gpui_platform::application().run(move |cx: &mut App| {
        let opened = cx.open_window(WindowOptions::default(), move |window, cx| {
            cx.new(|cx| Phone::new(session.clone(), window, cx))
        });
        cx.spawn(async move |_| {
            if let Err(error) = opened.await {
                eprintln!("phone: window: {error}");
            }
        })
        .detach();
        cx.activate(true);
    });
}

/// A shell that writes back what it is sent, with a prompt after Return.
struct Echo {
    sender: tokio::sync::mpsc::UnboundedSender<Output>,
    output: tokio::sync::mpsc::UnboundedReceiver<Output>,
}

impl Echo {
    fn new() -> Self {
        let (sender, output) = tokio::sync::mpsc::unbounded_channel();
        let banner = [b"Cordis on this device".as_slice(), PROMPT].concat();
        let _ = sender.send(Output::Bytes(banner));
        Self { sender, output }
    }
}

impl Producer for Echo {
    async fn write(&mut self, bytes: Vec<u8>) -> Result<(), ProducerError> {
        let mut echoed = Vec::with_capacity(bytes.len());
        for byte in bytes {
            match byte {
                b'\r' => echoed.extend_from_slice(PROMPT),
                // Delete: back over the last cell and blank it.
                0x7f => echoed.extend_from_slice(b"\x08 \x08"),
                _ => echoed.push(byte),
            }
        }
        self.sender.send(Output::Bytes(echoed)).map_err(ProducerError::new)
    }

    async fn resize(&mut self, _: ScreenSize, _: Option<[u32; 2]>) -> Result<(), ProducerError> {
        Ok(())
    }

    async fn next_output(&mut self) -> Option<Output> {
        self.output.recv().await
    }

    async fn close(self) {}
}

/// The one window: a terminal, or nothing when no surface could be made.
struct Phone {
    terminal: Option<Entity<TerminalView>>,
    _events: Option<gpui::Subscription>,
}

impl Phone {
    fn new(session: Arc<TerminalSession>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let surface = match ChildSurface::attach(window) {
            Ok(surface) => surface,
            Err(problem) => {
                eprintln!("phone: no terminal here: {problem}");
                return Self { terminal: None, _events: None };
            }
        };
        let terminal =
            cx.new(|cx| TerminalView::new(session, surface, TerminalStyle::default(), cx));
        let events = cx.subscribe(&terminal, |_, _, event: &TerminalEvent, _| {
            if let TerminalEvent::SurfaceFailed(problem) = event {
                eprintln!("phone: terminal: {problem}");
            }
        });
        window.focus(&terminal.focus_handle(cx), cx);
        Self { terminal: Some(terminal), _events: Some(events) }
    }
}

impl Render for Phone {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Clear of the status bar, the home indicator and the keyboard: on
        // a Mac every inset is zero.
        let inset = window.insets().effective();
        div()
            .size_full()
            .bg(rgb(0x12141A))
            .pt(inset.top)
            .pr(inset.right)
            .pb(inset.bottom)
            .pl(inset.left)
            .children(self.terminal.clone())
    }
}
