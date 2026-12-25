//! The installed page, as a child web view over the inspector column — on
//! a phone, over the plugin's screen. A background page is in no window.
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

use cordis_desktop_core::web_plugins::PageCall;
use cordis_ui::Rect;
#[cfg(windows)]
use cordis_view::{SurfaceClip, SurfaceOverlay, snap_device_bounds};
use wry::http::Response;
use wry::http::header::{CONTENT_SECURITY_POLICY, CONTENT_TYPE};

#[cfg(not(windows))]
use super::apple_page_isolation as isolation;
#[cfg(windows)]
use super::windows::web_page as isolation;

/// The policy governs what a page fetches. A peer connection is not a fetch,
/// so its constructors are removed from frames that run the initialization
/// script. The platform network rules cover regular resource requests.
const ISOLATE: &str = r#"
(function () {
  var names = [
    "RTCPeerConnection", "webkitRTCPeerConnection", "RTCDataChannel", "RTCSessionDescription",
    "RTCIceCandidate", "RTCRtpSender", "RTCRtpReceiver", "RTCRtpTransceiver", "WebTransport"
  ];
  for (var i = 0; i < names.length; i++) {
    try {
      Object.defineProperty(window, names[i], {
        value: undefined, writable: false, configurable: false
      });
    } catch (error) {}
  }
})();
"#;

const IPC_CAPACITY: usize = 32;

#[derive(Clone, Copy, PartialEq)]
struct PagePlacement {
    rect: Rect,
    #[cfg(windows)]
    pixels: gpui::Bounds<gpui::DevicePixels>,
}

impl PagePlacement {
    fn new(
        rect: Rect,
        #[cfg_attr(not(windows), allow(unused_variables))] window: &gpui::Window,
    ) -> Self {
        #[cfg(windows)]
        let pixels = snap_device_bounds(
            gpui::Bounds::new(
                gpui::point(gpui::px(rect.x), gpui::px(rect.y)),
                gpui::size(gpui::px(rect.width.max(0.0)), gpui::px(rect.height.max(0.0))),
            ),
            window.scale_factor(),
        );
        Self {
            rect,
            #[cfg(windows)]
            pixels,
        }
    }

    fn bounds(&self) -> wry::Rect {
        #[cfg(windows)]
        return wry::Rect {
            position: wry::dpi::PhysicalPosition::new(
                self.pixels.origin.x.0,
                self.pixels.origin.y.0,
            )
            .into(),
            size: wry::dpi::PhysicalSize::new(self.pixels.size.width.0, self.pixels.size.height.0)
                .into(),
        };
        #[cfg(not(windows))]
        wry::Rect {
            position: wry::dpi::LogicalPosition::new(
                f64::from(self.rect.x),
                f64::from(self.rect.y),
            )
            .into(),
            size: wry::dpi::LogicalSize::new(
                f64::from(self.rect.width.max(0.0)),
                f64::from(self.rect.height.max(0.0)),
            )
            .into(),
        }
    }

    #[cfg(windows)]
    fn clip(
        &self,
        window: &gpui::Window,
        overlays: impl IntoIterator<Item = SurfaceOverlay>,
    ) -> SurfaceClip {
        SurfaceClip::from_logical_overlays(self.pixels, window.scale_factor(), overlays)
    }
}

pub struct PageView {
    #[cfg(not(windows))]
    webview: Rc<wry::WebView>,
    #[cfg(windows)]
    webview: Rc<RefCell<Option<Rc<wry::WebView>>>>,
    #[cfg(windows)]
    look: Rc<Cell<Option<isolation::PageLook>>>,
    call: Arc<dyn PageCall>,
    pending: mpsc::Receiver<String>,
    ready: Rc<Cell<bool>>,
    placed: Rc<Cell<PagePlacement>>,
    #[cfg(windows)]
    clip: Rc<RefCell<SurfaceClip>>,
    #[cfg(windows)]
    overlays: Vec<SurfaceOverlay>,
    #[cfg(windows)]
    tooltip: Option<SurfaceOverlay>,
    #[cfg(windows)]
    interactive: Rc<Cell<bool>>,
    #[cfg(windows)]
    popup_escape: Rc<Cell<bool>>,
    #[cfg(windows)]
    failed: Rc<Cell<bool>>,
    active: Arc<AtomicBool>,
    background: bool,
}

impl PageView {
    /// Main thread only, which is where the window draws.
    pub fn open(
        window: &gpui::Window,
        page: &cordis_desktop_core::web_plugins::WebPage,
        rect: Rect,
        background: bool,
        popup: bool,
        #[cfg(windows)] overlays: &[SurfaceOverlay],
        #[cfg(windows)] look: Option<isolation::PageLook>,
    ) -> Result<Self, String> {
        #[cfg(not(windows))]
        let mtm = objc2::MainThreadMarker::new().ok_or("off the main thread")?;
        let url =
            cordis_desktop_core::web_plugins::page_url(&page.root, &page.entry).ok_or("missing")?;
        let (post, requests) = mpsc::sync_channel::<String>(IPC_CAPACITY);
        let (replies, pending) = mpsc::sync_channel(IPC_CAPACITY);
        let call = Arc::clone(&page.call);
        let worker = Arc::clone(&call);
        let active = Arc::new(AtomicBool::new(true));
        let worker_active = active.clone();
        std::thread::Builder::new()
            .name("cordis-web-plugin".into())
            .spawn(move || {
                while let Ok(body) = requests.recv() {
                    if !worker_active.load(Ordering::Acquire) {
                        break;
                    }
                    if let Some(script) =
                        cordis_desktop_core::web_plugins::dispatch(&body, worker.as_ref())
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
            cordis_desktop_core::web_plugins::bridge_script(call.as_ref(), background, popup);
        #[cfg(windows)]
        let origin = isolation::Origin::new();
        #[cfg(windows)]
        let (asset_origin, ipc_origin, navigation_origin) =
            (origin.clone(), origin.clone(), origin.clone());
        #[cfg(windows)]
        let protocol = origin.name.clone();
        #[cfg(not(windows))]
        let protocol = "plugin".to_owned();
        let placement = PagePlacement::new(rect, window);
        #[cfg(windows)]
        let clip = Rc::new(RefCell::new(placement.clip(window, overlays.iter().copied())));
        let builder =
            wry::WebViewBuilder::new()
                .with_bounds(placement.bounds())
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
                .with_navigation_handler(move |url| {
                    #[cfg(windows)]
                    return navigation_origin.allows(&url);
                    #[cfg(not(windows))]
                    cordis_desktop_core::web_plugins::navigation_allowed(&url)
                })
                .with_new_window_req_handler(|_url, _features| wry::NewWindowResponse::Deny)
                .with_download_started_handler(|_url, _path| false)
                .with_custom_protocol(protocol, move |_id, request| {
                    let uri = request.uri().to_string();
                    #[cfg(windows)]
                    let uri = asset_origin.to_package(&uri).unwrap_or_default();
                    asset(&root, &uri)
                })
                .with_ipc_handler(move |request| {
                    if !ipc_active.load(Ordering::Acquire) {
                        return;
                    }
                    #[cfg(windows)]
                    if !ipc_origin.allows(&request.uri().to_string()) {
                        return;
                    }
                    let body = request.into_body();
                    if body == "cordis.ready" {
                        ipc_ready.set(true);
                        ipc_call.wake();
                        return;
                    }
                    if body.len() > cordis_desktop_core::web_plugins::MAX_IPC {
                        return;
                    }
                    let view = ipc_target.borrow().upgrade();
                    if let Err(
                        mpsc::TrySendError::Full(body) | mpsc::TrySendError::Disconnected(body),
                    ) = post.try_send(body)
                        && let Some(script) = cordis_desktop_core::web_plugins::unavailable(&body)
                        && let Some(view) = view
                    {
                        let _ = view.evaluate_script(&script);
                    }
                });
        let placed = Rc::new(Cell::new(placement));
        #[cfg(windows)]
        let look = Rc::new(Cell::new(look));
        #[cfg(windows)]
        let interactive = Rc::new(Cell::new(true));
        #[cfg(windows)]
        let popup_escape = Rc::new(Cell::new(false));
        #[cfg(not(windows))]
        let webview = {
            let view = Rc::new(builder.build_as_child(window).map_err(|error| error.to_string())?);
            *target.borrow_mut() = Rc::downgrade(&view);
            if background {
                isolation::detach(&view);
            }
            #[cfg(target_os = "ios")]
            isolation::set_frame(&view, placement.rect);
            isolation::load(&view, url, mtm)?;
            if popup {
                let _ = view.focus();
            }
            view
        };
        #[cfg(windows)]
        let (webview, failed) = {
            let parent = isolation::Parent::of(window).ok_or("missing Win32 window")?;
            let slot = Rc::new(RefCell::new(None));
            let failed = Rc::new(Cell::new(false));
            let (start_slot, start_failed, start_active, start_call, start_placement) =
                (slot.clone(), failed.clone(), active.clone(), call.clone(), placed.clone());
            let start_clip = clip.clone();
            let start_look = look.clone();
            let start_interactive = interactive.clone();
            let start_escape = popup_escape.clone();
            isolation::after_update(parent, move || {
                if !start_active.load(Ordering::Acquire) {
                    return;
                }
                let build = || {
                    let initial_look = start_look.get();
                    let builder = isolation::configure(builder).with_visible(false);
                    let builder = if let Some(look) = initial_look {
                        look.configure(builder)
                    } else {
                        builder
                    };
                    let view = Rc::new(
                        builder.build_as_child(&parent).map_err(|error| error.to_string())?,
                    );
                    if start_active.load(Ordering::Acquire) {
                        if let Some(latest) = start_look.get() {
                            latest.apply(None, &view);
                        }
                        *target.borrow_mut() = Rc::downgrade(&view);
                        isolation::load(&view, &url, &origin)?;
                        if popup {
                            let (escape, call) = (start_escape.clone(), start_call.clone());
                            isolation::on_popup_escape(&view, move || {
                                if !escape.replace(true) {
                                    call.wake();
                                }
                            })?;
                        }
                        let placement = start_placement.get();
                        let clip = start_clip.borrow().clone();
                        let rect = placement.rect;
                        let visible = !background && rect.width > 0.0 && rect.height > 0.0;
                        let _ = view.set_bounds(placement.bounds());
                        if !clip.is_unclipped()
                            && let Err(error) = isolation::set_clip(&view, &clip)
                        {
                            start_clip.replace(SurfaceClip::default());
                            eprintln!("Could not update Windows plugin page: {error}");
                        }
                        let interactive = start_interactive.get();
                        if !interactive {
                            isolation::set_interactive(&view, false);
                        }
                        let _ = view.set_visible(visible);
                        if popup && visible && interactive {
                            let _ = view.focus();
                        }
                        *start_slot.borrow_mut() = Some(view);
                    }
                    Ok::<(), String>(())
                };
                if let Err(error) = build() {
                    eprintln!("Could not open Windows plugin page: {error}");
                    start_failed.set(true);
                    start_call.wake();
                }
            })?;
            (slot, failed)
        };
        let view = Self {
            webview,
            #[cfg(windows)]
            look,
            call,
            pending,
            ready,
            placed,
            #[cfg(windows)]
            clip,
            #[cfg(windows)]
            overlays: overlays.to_vec(),
            #[cfg(windows)]
            tooltip: None,
            #[cfg(windows)]
            interactive,
            #[cfg(windows)]
            popup_escape,
            #[cfg(windows)]
            failed,
            active,
            background,
        };
        view.shown(rect);
        Ok(view)
    }

    #[cfg(windows)]
    pub(crate) fn set_look(&self, look: isolation::PageLook) {
        if let Some(previous) = self.look.replace(Some(look))
            && previous != look
            && let Some(view) = self.view()
        {
            look.apply(Some(previous), &view);
        }
    }

    /// Tells the page's call whether the person can see it. A background
    /// page never is; the call forgets when the view closes.
    fn shown(&self, rect: Rect) {
        if !self.background {
            let on = rect.width > 0.0 && rect.height > 0.0;
            self.call.call(
                cordis_desktop_core::web_plugins::PAGE_SHOWN,
                if on { "true" } else { "false" },
            );
        }
    }

    /// Moves the view to `rect` and delivers anything the page is waiting on.
    pub fn place(
        &mut self,
        rect: Rect,
        window: &gpui::Window,
        #[cfg(windows)] overlays: &[SurfaceOverlay],
    ) {
        self.flush();
        // A background page is in no window and never shown: there is
        // nowhere to put it, and wry's placing assumes a window.
        if self.background {
            return;
        }
        let placement = PagePlacement::new(rect, window);
        let previous = self.placed.replace(placement);
        #[cfg(windows)]
        let next_clip = {
            self.overlays.clear();
            self.overlays.extend_from_slice(overlays);
            self.next_clip(window)
        };
        #[cfg(windows)]
        let clip_changed = *self.clip.borrow() != next_clip;
        #[cfg(not(windows))]
        let clip_changed = false;
        if previous == placement && !clip_changed {
            return;
        }
        let logical_changed = previous.rect != rect;
        let view = self.view();
        if previous != placement
            && let Some(view) = &view
        {
            #[cfg(target_os = "ios")]
            isolation::set_frame(view, rect);
            #[cfg(not(target_os = "ios"))]
            let _ = view.set_bounds(placement.bounds());
        }
        #[cfg(windows)]
        if clip_changed {
            self.apply_clip(view.as_deref(), next_clip);
        }
        if logical_changed {
            if let Some(view) = &view {
                let on = rect.width > 0.0 && rect.height > 0.0;
                let _ = view.set_visible(on && !self.background && !self.refused());
            }
            self.shown(rect);
        }
    }

    /// The tooltip is placed after the workspace has laid out the native page.
    #[cfg(windows)]
    pub(crate) fn set_tooltip_overlay(
        &mut self,
        tooltip: Option<SurfaceOverlay>,
        window: &gpui::Window,
    ) {
        if self.tooltip == tooltip {
            return;
        }
        self.tooltip = tooltip;
        let next = self.next_clip(window);
        if *self.clip.borrow() != next {
            self.apply_clip(self.view().as_deref(), next);
        }
    }

    #[cfg(windows)]
    pub(crate) fn set_interactive(&self, interactive: bool) {
        if self.interactive.replace(interactive) != interactive
            && let Some(view) = self.view()
        {
            isolation::set_interactive(&view, interactive);
        }
    }

    #[cfg(windows)]
    pub(crate) fn take_popup_escape(&self) -> bool {
        self.popup_escape.replace(false)
    }

    #[cfg(windows)]
    fn next_clip(&self, window: &gpui::Window) -> SurfaceClip {
        self.placed.get().clip(window, self.overlays.iter().copied().chain(self.tooltip))
    }

    #[cfg(windows)]
    fn apply_clip(&self, view: Option<&wry::WebView>, clip: SurfaceClip) {
        match view.map_or(Ok(()), |view| isolation::set_clip(view, &clip)) {
            Ok(()) => {
                self.clip.replace(clip);
            }
            Err(error) => eprintln!("Could not update Windows plugin page: {error}"),
        }
    }

    /// The page cannot be opened with the platform's isolation rules.
    pub(crate) fn refused(&self) -> bool {
        #[cfg(windows)]
        return self.failed.get();
        #[cfg(not(windows))]
        isolation::refused()
    }

    fn view(&self) -> Option<Rc<wry::WebView>> {
        #[cfg(windows)]
        return self.webview.borrow().clone();
        #[cfg(not(windows))]
        Some(self.webview.clone())
    }

    pub(crate) fn flush(&mut self) {
        if !self.ready.get() {
            return;
        }
        let Some(view) = self.view() else { return };
        let events = self.call.take_events();
        for script in self.pending.try_iter().take(IPC_CAPACITY) {
            let _ = view.evaluate_script(&script);
        }
        for message in events {
            let script = cordis_desktop_core::web_plugins::event_script(&message);
            let _ = view.evaluate_script(&script);
        }
    }
}

impl Drop for PageView {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
        self.call.page_closed();
    }
}

fn asset(root: &Path, uri: &str) -> Response<Cow<'static, [u8]>> {
    match cordis_desktop_core::web_plugins::read_asset(root, uri) {
        Some((mime, bytes)) => respond(200, mime, bytes),
        None => respond(404, "text/plain; charset=utf-8", Vec::new()),
    }
}

fn respond(status: u16, mime: &'static str, bytes: Vec<u8>) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, mime)
        .header(CONTENT_SECURITY_POLICY, isolation::CSP)
        .body(Cow::Owned(bytes))
        .unwrap_or_else(|_| Response::new(Cow::Owned(Vec::new())))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use cordis_desktop_core::web_plugins::{PAGE_SHOWN, WebPage};
    use gpui::{AppContext, IntoElement, Render, Styled, Window, WindowOptions, div};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::{sync::atomic::AtomicUsize, time::Duration};
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        ClientToScreen, CreateRectRgn, DeleteObject, GetDC, GetPixel, GetWindowRgn, PtInRegion,
        RGN_ERROR, ReleaseDC,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetFocus, IsWindowEnabled, MAPVK_VK_TO_VSC, MapVirtualKeyW, SetFocus, VK_ESCAPE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetWindowRect, HWND_NOTOPMOST, HWND_TOPMOST, IsChild,
        IsWindowVisible, PostMessageW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageW,
        SetWindowPos, WM_DPICHANGED, WM_KEYDOWN, WM_KEYUP, WindowFromPoint,
    };

    fn page_pixels(window: HWND, scale: f32, points: [(f32, f32); 3]) -> Option<[u32; 3]> {
        let mut pixels = [0; 3];
        for (i, (x, y)) in points.into_iter().enumerate() {
            let mut point = POINT { x: (x * scale).round() as i32, y: (y * scale).round() as i32 };
            // SAFETY: sample only the visible surface of the test window and its children.
            unsafe {
                if ClientToScreen(window, &mut point) == 0
                    || GetAncestor(WindowFromPoint(point), GA_ROOT) != window
                {
                    return None;
                }
                let screen = GetDC(std::ptr::null_mut());
                if screen.is_null() {
                    return None;
                }
                pixels[i] = GetPixel(screen, point.x, point.y);
                ReleaseDC(std::ptr::null_mut(), screen);
            }
        }
        Some(pixels)
    }

    fn pixel_matches(actual: u32, rgb: u32) -> bool {
        if actual == u32::MAX {
            return false;
        }
        let [red, green, blue, _] = actual.to_le_bytes();
        let [_, expected_red, expected_green, expected_blue] = rgb.to_be_bytes();
        [red, green, blue]
            .into_iter()
            .zip([expected_red, expected_green, expected_blue])
            .all(|(actual, expected)| actual.abs_diff(expected) <= 3)
    }

    #[test]
    #[ignore = "requires the installed Edge WebView2 runtime and a desktop session"]
    fn a_native_plugin_page_tracks_dpi_and_overlay_regions() {
        if !crate::tests::in_compositor_process() {
            return;
        }

        #[derive(Default)]
        struct Call(AtomicUsize);

        impl PageCall for Call {
            fn call(&self, method: &str, _: &str) -> String {
                if method == PAGE_SHOWN {
                    self.0.fetch_add(1, Ordering::Relaxed);
                }
                "null".into()
            }
        }

        const PANEL: Rect = Rect { x: 10.75, y: 20.25, width: 100.375, height: 80.25 };
        const HOST_TINT: u32 = 0x322547;
        const SOLID_WEBVIEW: u32 = 0xE2E9F1;
        let dark_glass =
            isolation::PageLook::new(cordis_ui_gpui::Ink::for_dark(true).on(HOST_TINT), true, true);
        let light_solid = isolation::PageLook::new(
            cordis_ui_gpui::Ink::for_dark(false).on(SOLID_WEBVIEW),
            false,
            false,
        );

        fn overlay() -> SurfaceOverlay {
            SurfaceOverlay {
                bounds: gpui::Bounds::new(
                    gpui::point(gpui::px(20.0), gpui::px(28.0)),
                    gpui::size(gpui::px(45.0), gpui::px(22.0)),
                ),
                radius: gpui::px(8.0),
            }
        }

        fn tooltip() -> SurfaceOverlay {
            SurfaceOverlay {
                bounds: gpui::Bounds::new(
                    gpui::point(gpui::px(70.0), gpui::px(34.0)),
                    gpui::size(gpui::px(32.0), gpui::px(18.0)),
                ),
                radius: gpui::px(6.0),
            }
        }

        struct Panel {
            page: PageView,
            covered: bool,
        }

        impl Render for Panel {
            fn render(
                &mut self,
                window: &mut Window,
                _: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let area = [overlay()];
                self.page.place(PANEL, window, if self.covered { &area } else { &[] });
                div().size_full().bg(gpui::rgb(HOST_TINT))
            }
        }

        let root = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(uuid::Uuid::new_v4().to_string());
        let entry = root.join("panel.html");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(
            &entry,
            r#"<!doctype html><title>Plugin panel test</title>
<style>
  #authored, #default-ink { position: fixed; top: 31px; width: 16px; height: 20px; }
  #authored { left: 55px; background: #d58a2c; }
  #default-ink { left: 77px; background: CanvasText; }
  @media (prefers-color-scheme: dark) { #authored { background: #5da7d3; } }
</style>
<div id="authored"></div><div id="default-ink"></div>"#,
        )
        .unwrap();
        let call = Arc::new(Call::default());
        let page = WebPage { root: root.clone(), entry: entry.clone(), call: call.clone() };
        let observed = Rc::new(RefCell::new(Vec::new()));
        let samples = observed.clone();
        let observed_colors = Rc::new(RefCell::new(Vec::new()));
        let color_samples = observed_colors.clone();
        let observed_input = Rc::new(RefCell::new(Vec::new()));
        let input_samples = observed_input.clone();
        let placements = [
            (96, [11, 20, 100, 80], true, false),
            (120, [13, 25, 126, 101], true, true),
            (144, [16, 30, 151, 121], false, true),
            (96, [11, 20, 100, 80], true, true),
            (96, [11, 20, 100, 80], true, false),
            (96, [11, 20, 100, 80], false, false),
        ];
        let expected = |dpi: usize, pixels, covered: bool, tip: bool| {
            Some((dpi as f32 / 96.0, pixels, (covered || tip).then_some([!covered, true, !tip])))
        };
        gpui_platform::application().run(move |cx| {
            let opening = cx.open_window(
                WindowOptions { focus: false, ..Default::default() },
                move |window, cx| {
                    let page = PageView::open(
                        window,
                        &page,
                        PANEL,
                        false,
                        true,
                        &[overlay()],
                        Some(light_solid),
                    )
                    .unwrap();
                    // The palette and theme can change before the native controller is ready.
                    page.set_look(dark_glass);
                    page.set_interactive(false);
                    cx.new(|_| Panel { page, covered: true })
                },
            );
            cx.spawn(async move |cx| {
                let window = opening.await.unwrap();
                let handle = window
                    .update(cx, |_, window, _| {
                        let RawWindowHandle::Win32(handle) =
                            window.window_handle().unwrap().as_raw()
                        else {
                            unreachable!("Windows test host")
                        };
                        handle.hwnd.get()
                    })
                    .unwrap();
                let hwnd = handle as HWND;
                let position_flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                // SAFETY: keep the test window visible for sampling without taking focus.
                unsafe { SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, position_flags) };
                for (look, background, authored, dark, interactive) in [
                    (dark_glass, HOST_TINT, 0x5DA7D3, true, false),
                    (light_solid, SOLID_WEBVIEW, 0xD58A2C, false, true),
                    (dark_glass, HOST_TINT, 0x5DA7D3, true, false),
                    (dark_glass, HOST_TINT, 0x5DA7D3, true, true),
                ] {
                    let scale = window
                        .update(cx, |panel, window, _| {
                            panel.page.set_look(look);
                            panel.page.set_interactive(interactive);
                            window.scale_factor()
                        })
                        .unwrap();
                    let mut pixels = None;
                    let mut matched = false;
                    for _ in 0..250 {
                        pixels = page_pixels(
                            hwnd,
                            scale,
                            [
                                (PANEL.x + 14.0, PANEL.y + 52.0),
                                (PANEL.x + 63.0, PANEL.y + 41.0),
                                (PANEL.x + 85.0, PANEL.y + 41.0),
                            ],
                        );
                        matched = pixels.is_some_and(|[surface, block, text]| {
                            let text = text.to_le_bytes();
                            let readable = if dark {
                                text[..3].iter().all(|channel| *channel > 150)
                            } else {
                                text[..3].iter().all(|channel| *channel < 75)
                            };
                            pixel_matches(surface, background)
                                && pixel_matches(block, authored)
                                && readable
                        });
                        if matched {
                            break;
                        }
                        cx.background_executor().timer(Duration::from_millis(20)).await;
                    }
                    color_samples.borrow_mut().push((matched, pixels));
                    let state = window
                        .update(cx, |panel, _, _| {
                            let view = panel.page.view()?;
                            let child = isolation::container(&view).ok()?.get() as HWND;
                            let mut point = POINT {
                                x: ((PANEL.x + 63.0) * scale).round() as i32,
                                y: ((PANEL.y + 41.0) * scale).round() as i32,
                            };
                            // SAFETY: sample visibility and hit testing on the fixture's child.
                            unsafe {
                                if ClientToScreen(hwnd, &mut point) == 0 {
                                    return None;
                                }
                                let hit = WindowFromPoint(point);
                                Some((
                                    IsWindowVisible(child) != 0,
                                    IsWindowEnabled(child) != 0,
                                    hit == hwnd,
                                    hit == child || IsChild(child, hit) != 0,
                                ))
                            }
                        })
                        .unwrap();
                    input_samples.borrow_mut().push(state);
                }
                unsafe { SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, position_flags) };
                for (dpi, pixels, covered, tip) in placements {
                    let mut frame = RECT::default();
                    // SAFETY: this test owns the live HWND and supplies the suggested frame
                    // through the end of the synchronous message.
                    unsafe {
                        assert_ne!(GetWindowRect(hwnd, &mut frame), 0);
                        // Drive GPUI's resize callback even on a single monitor.
                        frame.right += 4;
                        SendMessageW(
                            hwnd,
                            WM_DPICHANGED,
                            (dpi << 16) | dpi,
                            &raw const frame as isize,
                        );
                    }
                    window
                        .update(cx, |panel, _, cx| {
                            panel.covered = covered;
                            cx.notify();
                        })
                        .unwrap();
                    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
                        .unwrap();
                    window
                        .update(cx, |panel, window, _| {
                            panel.page.set_tooltip_overlay(tip.then(tooltip), window);
                        })
                        .unwrap();
                    // The next layout must keep the tooltip until the host dismisses it.
                    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
                        .unwrap();
                    let mut actual = None;
                    for _ in 0..250 {
                        actual = window
                            .update(cx, |panel, window, _| {
                                let view = panel.page.view()?;
                                let bounds = view.bounds().ok()?;
                                let origin = bounds.position.to_physical::<i32>(1.0);
                                let size = bounds.size.to_physical::<i32>(1.0);
                                let scale = window.scale_factor();
                                let hwnd = isolation::container(&view).ok()?.get() as HWND;
                                // SAFETY: this test owns the live WebView child. GDI copies
                                // its region into the handle allocated and freed here.
                                let clip = unsafe {
                                    let region = CreateRectRgn(0, 0, 0, 0);
                                    if region.is_null() {
                                        return None;
                                    }
                                    let clip =
                                        (GetWindowRgn(hwnd, region) != RGN_ERROR).then(|| {
                                            [(40.0_f32, 40.0_f32), (20.0, 28.0), (75.0, 40.0)].map(
                                                |(x, y)| {
                                                    PtInRegion(
                                                        region,
                                                        (x * scale).round() as i32 - origin.x,
                                                        (y * scale).round() as i32 - origin.y,
                                                    ) != 0
                                                },
                                            )
                                        });
                                    DeleteObject(region);
                                    clip
                                };
                                Some((scale, [origin.x, origin.y, size.width, size.height], clip))
                            })
                            .unwrap();
                        if actual == expected(dpi, pixels, covered, tip) {
                            break;
                        }
                        cx.background_executor().timer(Duration::from_millis(20)).await;
                    }
                    samples.borrow_mut().push(actual);
                }
                window
                    .update(cx, |panel, _, _| {
                        let view = panel.page.view().unwrap();
                        // SAFETY: this is the fixture's own window.
                        unsafe { SetFocus(hwnd) };
                        view.focus().unwrap();
                    })
                    .unwrap();
                let mut escaped = false;
                let mut sent = false;
                for _ in 0..100 {
                    escaped = window
                        .update(cx, |panel, _, _| {
                            if sent {
                                return panel.page.take_popup_escape();
                            }
                            let view = panel.page.view().unwrap();
                            let child = isolation::container(&view).unwrap().get() as HWND;
                            // SAFETY: send only to the fixture's focused WebView2 child.
                            unsafe {
                                let target = GetFocus();
                                if target == child || IsChild(child, target) != 0 {
                                    let key = usize::from(VK_ESCAPE);
                                    let scan =
                                        MapVirtualKeyW(u32::from(VK_ESCAPE), MAPVK_VK_TO_VSC);
                                    let bits = 1 | (scan << 16);
                                    assert_ne!(
                                        PostMessageW(target, WM_KEYDOWN, key, bits as isize),
                                        0
                                    );
                                    assert_ne!(
                                        PostMessageW(
                                            target,
                                            WM_KEYUP,
                                            key,
                                            (bits | 0xc0000000) as isize
                                        ),
                                        0
                                    );
                                    sent = true;
                                }
                            }
                            false
                        })
                        .unwrap();
                    if escaped {
                        break;
                    }
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                }
                assert!(sent, "the native fixture never received focus");
                assert!(escaped, "Escape did not leave the focused WebView2 popup");
                window.update(cx, |panel, _, _| panel.page.set_interactive(false)).unwrap();
                // SAFETY: the popup's parent is the fixture's own HWND.
                assert_eq!(unsafe { GetFocus() }, hwnd);
                cx.update_window(window.into(), |_, window, cx| {
                    window.remove_window();
                    cx.quit();
                })
                .unwrap();
            })
            .detach();
        });
        std::fs::remove_file(entry).unwrap();
        std::fs::remove_dir(root).unwrap();
        let colors = observed_colors.borrow();
        assert_eq!(colors.len(), 4);
        assert!(colors.iter().all(|(matched, _)| *matched), "{colors:06x?}");
        assert_eq!(
            *observed_input.borrow(),
            [false, true, false, true].map(|enabled| Some((true, enabled, !enabled, enabled)))
        );
        assert_eq!(
            *observed.borrow(),
            placements.map(|(dpi, pixels, covered, tip)| expected(dpi, pixels, covered, tip))
        );
        assert_eq!(call.0.load(Ordering::Relaxed), 1);
    }
}
