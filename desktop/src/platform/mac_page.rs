//! The installed page, as a child web view over the inspector column.
//!
//! The view reads the package through `plugin://localhost/` and nothing
//! else. A call from the page is answered on a worker: `host.ask` waits
//! for this thread, so it must not run here.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use tether_desktop_core::web_plugins::PageCall;
use tether_ui::Rect;
use wry::http::header::{CONTENT_SECURITY_POLICY, CONTENT_TYPE};
use wry::http::{Request, Response};

use super::mac_page_isolation::{self as isolation, CSP, ISOLATE};

const IPC_CAPACITY: usize = 32;

pub struct PageView {
    webview: Rc<wry::WebView>,
    call: Arc<dyn PageCall>,
    pending: mpsc::Receiver<String>,
    ready: Rc<Cell<bool>>,
    placed: Option<Rect>,
    active: Arc<AtomicBool>,
    background: bool,
}

impl PageView {
    /// Main thread only, which is where the window draws.
    pub fn open(
        window: &gpui::Window,
        page: &tether_desktop_core::web_plugins::WebPage,
        rect: Rect,
        background: bool,
        popup: bool,
    ) -> Result<Self, String> {
        let mtm = objc2::MainThreadMarker::new().ok_or("off the main thread")?;
        let url =
            tether_desktop_core::web_plugins::page_url(&page.root, &page.entry).ok_or("missing")?;
        let (post, requests) = mpsc::sync_channel::<String>(IPC_CAPACITY);
        let (replies, pending) = mpsc::sync_channel(IPC_CAPACITY);
        let call = Arc::clone(&page.call);
        let worker = Arc::clone(&call);
        let active = Arc::new(AtomicBool::new(true));
        let worker_active = active.clone();
        std::thread::Builder::new()
            .name("tether-web-plugin".into())
            .spawn(move || {
                while let Ok(body) = requests.recv() {
                    if !worker_active.load(Ordering::Acquire) {
                        break;
                    }
                    if let Some(script) =
                        tether_desktop_core::web_plugins::dispatch(&body, worker.as_ref())
                    {
                        if !worker_active.load(Ordering::Acquire) || replies.send(script).is_err() {
                            // Drop owns page shutdown. This worker can finish after a
                            // replacement view has opened on the same bridge.
                            break;
                        }
                        worker.reply_queued();
                        worker.wake();
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        let target = Rc::new(RefCell::new(Weak::<wry::WebView>::new()));
        let ipc_target = target.clone();
        let ready = Rc::new(Cell::new(false));
        let ipc_ready = ready.clone();
        let ipc_call = call.clone();
        let ipc_active = active.clone();
        let load_call = call.clone();
        let load_active = active.clone();
        let root = page.root.clone();
        let script =
            tether_desktop_core::web_plugins::bridge_script(call.as_ref(), background, popup);
        let webview =
            // No URL: nothing loads until the content rule list is on the view.
            wry::WebViewBuilder::new()
                .with_bounds(bounds(rect))
                .with_visible(!background)
                .with_incognito(true)
                .with_devtools(false)
                .with_initialization_script_for_main_only(ISOLATE, false)
                .with_initialization_script(&script)
                .with_on_page_load_handler(move |event, _| {
                    if load_active.load(Ordering::Acquire)
                        && matches!(event, wry::PageLoadEvent::Finished)
                    {
                        load_call.wake();
                    }
                })
                .with_drag_drop_handler(|_| true)
                .with_navigation_handler(|url| {
                    tether_desktop_core::web_plugins::navigation_allowed(&url)
                })
                .with_new_window_req_handler(|_url, _features| wry::NewWindowResponse::Deny)
                .with_download_started_handler(|_url, _path| false)
                .with_custom_protocol("plugin".to_owned(), move |_id, request| {
                    asset(&root, request)
                })
                .with_ipc_handler(move |request| {
                    if !ipc_active.load(Ordering::Acquire) {
                        return;
                    }
                    let body = request.into_body();
                    if body == "tether.ready" {
                        ipc_ready.set(true);
                        ipc_call.wake();
                        return;
                    }
                    if body.len() > tether_desktop_core::web_plugins::MAX_IPC {
                        return;
                    }
                    if let Err(
                        mpsc::TrySendError::Full(body) | mpsc::TrySendError::Disconnected(body),
                    ) = post.try_send(body)
                        && let Some(script) = tether_desktop_core::web_plugins::unavailable(&body)
                        && let Some(view) = ipc_target.borrow().upgrade()
                    {
                        let _ = view.evaluate_script(&script);
                    }
                })
                .build_as_child(window)
                .map_err(|error| error.to_string())?;
        let webview = Rc::new(webview);
        *target.borrow_mut() = Rc::downgrade(&webview);
        isolation::load(&webview, url, mtm)?;
        if popup {
            let _ = webview.focus();
        }
        let view = Self { webview, call, pending, ready, placed: Some(rect), active, background };
        view.shown(rect);
        Ok(view)
    }

    /// Tells the page's call whether the person can see it. A background
    /// page never is; the call forgets when the view closes.
    fn shown(&self, rect: Rect) {
        if !self.background {
            let on = rect.width > 0.0 && rect.height > 0.0;
            self.call.call(
                tether_desktop_core::web_plugins::PAGE_SHOWN,
                if on { "true" } else { "false" },
            );
        }
    }

    /// Moves the view to `rect` and delivers anything the page is waiting on.
    pub fn place(&mut self, rect: Rect) {
        self.flush();
        if self.placed == Some(rect) {
            return;
        }
        self.placed = Some(rect);
        let _ = self.webview.set_bounds(bounds(rect));
        let on = rect.width > 0.0 && rect.height > 0.0;
        let _ = self.webview.set_visible(on && !isolation::refused());
        self.shown(rect);
    }

    /// No page loads in this process: the network rules did not compile, so
    /// this view never will.
    pub(crate) fn refused(&self) -> bool {
        isolation::refused()
    }

    pub(crate) fn flush(&mut self) {
        if !self.ready.get() {
            return;
        }
        let events = self.call.take_events();
        for script in self.pending.try_iter().take(IPC_CAPACITY) {
            let _ = self.webview.evaluate_script(&script);
        }
        for message in events {
            let script = tether_desktop_core::web_plugins::event_script(&message);
            let _ = self.webview.evaluate_script(&script);
        }
    }
}

impl Drop for PageView {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
        self.call.page_closed();
    }
}

fn asset(root: &Path, request: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let uri = request.uri().to_string();
    match tether_desktop_core::web_plugins::read_asset(root, &uri) {
        Some((mime, bytes)) => respond(200, mime, bytes),
        None => respond(404, "text/plain; charset=utf-8", Vec::new()),
    }
}

fn respond(status: u16, mime: &'static str, bytes: Vec<u8>) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, mime)
        .header(CONTENT_SECURITY_POLICY, CSP)
        .body(Cow::Owned(bytes))
        .unwrap_or_else(|_| Response::new(Cow::Owned(Vec::new())))
}

fn bounds(rect: Rect) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::LogicalPosition::new(f64::from(rect.x), f64::from(rect.y)).into(),
        size: wry::dpi::LogicalSize::new(
            f64::from(rect.width.max(0.0)),
            f64::from(rect.height.max(0.0)),
        )
        .into(),
    }
}
