//! The Edge WebView2 boundary for installed plugin pages.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::num::NonZeroIsize;

use raw_window_handle::{
    HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    LaunchingExternalUriSchemeEventHandler, PermissionRequestedEventHandler,
    WebResourceRequestedEventHandler, take_pwstr,
};
use webview2_core::{HSTRING, Interface, PWSTR, w};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU,
    VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetParent, IsChild, IsWindow, PostMessageW, WM_APP, WM_NCDESTROY,
};
use wry::{WebViewBuilderExtWindows, WebViewExtWindows};

pub(in crate::platform) const CSP: &str = "default-src 'none'; script-src 'self' 'unsafe-inline'; \
    style-src 'self' 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'none'; \
    frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'";

const START_PAGE: u32 = WM_APP + 0x142;
const PACKAGE_URL: &str = "plugin://localhost";
const PAGE_COLOR_SCHEME: &str = r#"
(() => {
  const apply = () => {
    if (!document.head) return false;
    const style = document.createElement('style');
    style.textContent = ':where(:root) { color-scheme: light dark; }';
    document.head.prepend(style);
    return true;
  };
  if (!apply()) {
    const observer = new MutationObserver(() => { if (apply()) observer.disconnect(); });
    observer.observe(document, { childList: true, subtree: true });
  }
})();
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct PageLook {
    dark: Option<bool>,
    background: wry::RGBA,
}

impl PageLook {
    pub(crate) fn new(ink: cordis_ui_gpui::Ink, dark: bool, glass: bool) -> Self {
        let dark = ink.contrast.is_none().then_some(dark);
        let [_, red, green, blue] = ink.surface.to_be_bytes();
        let background =
            if glass && ink.contrast.is_none() { (0, 0, 0, 0) } else { (red, green, blue, 255) };
        Self { dark, background }
    }

    pub(in crate::platform) fn configure<'a>(
        self,
        builder: wry::WebViewBuilder<'a>,
    ) -> wry::WebViewBuilder<'a> {
        builder.with_background_color(self.background).with_initialization_script(PAGE_COLOR_SCHEME)
    }

    pub(in crate::platform) fn apply(self, previous: Option<Self>, view: &wry::WebView) {
        if previous.is_none_or(|old| self.background != old.background) {
            let _ = view.set_background_color(self.background);
        }
        if previous.is_none_or(|old| self.dark != old.dark) {
            // The profile's theme can leave page media queries following the OS.
            // Apply the workspace scheme directly to this page's renderer.
            let media = match self.dark {
                Some(true) => r#"{"features":[{"name":"prefers-color-scheme","value":"dark"}]}"#,
                Some(false) => r#"{"features":[{"name":"prefers-color-scheme","value":"light"}]}"#,
                None => r#"{"features":[]}"#,
            };
            // SAFETY: this is a fixed rendering command on the owning UI thread.
            let _ = unsafe {
                view.webview().CallDevToolsProtocolMethod(
                    w!("Emulation.setEmulatedMedia"),
                    &HSTRING::from(media),
                    &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
                )
            };
        }
    }
}

#[derive(Clone)]
pub(in crate::platform) struct Origin {
    pub name: String,
    mapped: String,
    custom: String,
}

impl Origin {
    pub fn new() -> Self {
        let name = format!("plugin-{}", uuid::Uuid::new_v4().simple());
        Self {
            mapped: format!("https://{name}.localhost"),
            custom: format!("{name}://localhost"),
            name,
        }
    }

    pub fn to_package(&self, url: &str) -> Option<String> {
        let suffix = url.strip_prefix(&self.mapped).or_else(|| url.strip_prefix(&self.custom))?;
        suffix.starts_with('/').then(|| format!("{PACKAGE_URL}{suffix}"))
    }

    fn to_webview(&self, url: &str) -> Option<String> {
        let suffix = url.strip_prefix(PACKAGE_URL)?;
        suffix.starts_with('/').then(|| format!("{}{suffix}", self.mapped))
    }

    pub fn allows(&self, url: &str) -> bool {
        self.to_package(url)
            .is_some_and(|url| cordis_desktop_core::web_plugins::navigation_allowed(&url))
    }
}

pub(in crate::platform) fn configure(builder: wry::WebViewBuilder<'_>) -> wry::WebViewBuilder<'_> {
    builder.with_https_scheme(true).with_additional_browser_args(
        "--disable-background-networking --disable-quic --dns-prefetch-disable --no-proxy-server \
         --host-resolver-rules=\"MAP * ~NOTFOUND\" \
         --force-webrtc-ip-handling-policy=disable_non_proxied_udp",
    )
}

pub(in crate::platform) fn container(view: &wry::WebView) -> Result<NonZeroIsize, String> {
    let mut hwnd = Default::default();
    // SAFETY: Wry creates the controller with its own container HWND on this thread.
    unsafe { view.controller().ParentWindow(&mut hwnd) }.map_err(|error| error.to_string())?;
    NonZeroIsize::new(hwnd.0 as isize).ok_or_else(|| "The plugin page has no child window.".into())
}

pub(in crate::platform) fn set_clip(
    view: &wry::WebView,
    clip: &cordis_view::SurfaceClip,
) -> Result<(), String> {
    let hwnd = container(view)?;
    // SAFETY: the WebView owns this live child on the current thread.
    unsafe { clip.apply(hwnd.get()) }
        .then_some(())
        .ok_or_else(|| "The plugin page's window region could not be set.".into())
}

pub(in crate::platform) fn set_interactive(view: &wry::WebView, interactive: bool) {
    let Ok(container) = container(view) else { return };
    let hwnd = container.get() as HWND;
    // SAFETY: this is the live WebView child on its owning GUI thread.
    unsafe {
        let focus = GetFocus();
        if !interactive && (focus == hwnd || IsChild(hwnd, focus) != 0) {
            SetFocus(GetParent(hwnd));
        }
        // A disabled child still paints, and Win32 routes its pointer input to the host.
        EnableWindow(hwnd, i32::from(interactive));
    }
}

pub(in crate::platform) fn on_popup_escape(
    view: &wry::WebView,
    dismiss: impl Fn() + 'static,
) -> Result<(), String> {
    let mut token = 0;
    // SAFETY: the controller belongs to this window thread. The handler only
    // requests a host update so the page can close after this callback returns.
    unsafe {
        view.controller().add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut key = 0;
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND_KEY_UP;
                args.VirtualKey(&mut key)?;
                args.KeyEventKind(&mut kind)?;
                if key == u32::from(VK_ESCAPE)
                    && kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                    && [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
                        .into_iter()
                        .all(|modifier| GetKeyState(i32::from(modifier)) >= 0)
                {
                    args.SetHandled(true)?;
                    let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
                    args.PhysicalKeyStatus(&mut status)?;
                    if !status.WasKeyDown.as_bool() {
                        dismiss();
                    }
                }
                Ok(())
            })),
            &mut token,
        )
    }
    .map_err(|error| error.to_string())
}

pub(in crate::platform) fn load(
    view: &wry::WebView,
    url: &str,
    origin: &Origin,
) -> Result<(), String> {
    let url = origin.to_webview(url).ok_or("Invalid plugin URL.")?;
    // SAFETY: the WebView2 interfaces are reached only on their owning
    // window thread. Install every handler before starting navigation.
    unsafe {
        let webview = view.controller().CoreWebView2().map_err(|error| error.to_string())?;
        let resource = webview.cast::<ICoreWebView2_22>().map_err(|_| {
            "The WebView2 runtime needs support for filtering worker and frame requests.".to_owned()
        })?;
        let external = webview.cast::<ICoreWebView2_18>().map_err(|error| error.to_string())?;
        let environment = view.environment();
        let origin = origin.clone();
        let mut token = 0;
        (|| -> webview2_core::Result<()> {
            let settings = webview.Settings()?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetAreDefaultContextMenusEnabled(false)?;
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
                settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
            }
            resource.AddWebResourceRequestedFilterWithRequestSourceKinds(
                w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
            webview.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let uri = {
                            let mut value = PWSTR::null();
                            args.Request()?.Uri(&mut value)?;
                            take_pwstr(value)
                        };
                        if !origin.allows(&uri) {
                            let denied = environment.CreateWebResourceResponse(
                                None,
                                403,
                                w!("Forbidden"),
                                w!("Content-Length: 0\r\n"),
                            )?;
                            args.SetResponse(&denied)?;
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            webview.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            external.add_LaunchingExternalUriScheme(
                &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            webview.Navigate(&HSTRING::from(url))?;
            Ok(())
        })()
        .map_err(|error| error.to_string())
    }
}

#[derive(Clone, Copy)]
pub(in crate::platform) struct Parent(NonZeroIsize);

impl Parent {
    pub fn of(window: &gpui::Window) -> Option<Self> {
        super::hwnd(window).and_then(|window| NonZeroIsize::new(window as isize)).map(Self)
    }

    fn hwnd(self) -> HWND {
        self.0.get() as HWND
    }
}

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: creation is dispatched to this HWND while its subclass
        // is installed. It can only be destroyed on the same thread.
        unsafe {
            Ok(WindowHandle::borrow_raw(RawWindowHandle::Win32(Win32WindowHandle::new(self.0))))
        }
    }
}

type Start = Box<dyn FnOnce()>;

#[derive(Default)]
struct Pending {
    starts: VecDeque<Start>,
    running: bool,
}

thread_local! {
    static PENDING: RefCell<HashMap<HWND, Pending>> = RefCell::default();
}

/// WebView2 pumps Win32 messages during initialization. Start it after
/// GPUI's current render/update has returned and serialize starts per HWND.
pub(in crate::platform) fn after_update(
    parent: Parent,
    start: impl FnOnce() + 'static,
) -> Result<(), String> {
    let window = parent.hwnd();
    // SAFETY: this is GPUI's live HWND on this thread.
    if unsafe { SetWindowSubclass(window, Some(window_proc), 0, 0) } == 0 {
        return Err("The plugin page could not be attached to its window.".into());
    }
    PENDING.with_borrow_mut(|windows| {
        let pending = windows.entry(window).or_default();
        if !pending.running
            && pending.starts.is_empty()
            && unsafe { PostMessageW(window, START_PAGE, 0, 0) } == 0
        {
            return Err("The plugin page could not be scheduled.".into());
        }
        pending.starts.push_back(Box::new(start));
        Ok(())
    })
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if message == START_PAGE {
        let start = PENDING.with_borrow_mut(|windows| {
            let pending = windows.get_mut(&window)?;
            if pending.running {
                return None;
            }
            let start = pending.starts.pop_front()?;
            pending.running = true;
            Some(start)
        });
        if let Some(start) = start {
            // SAFETY: avoids calling into WebView2 if the parent disappeared.
            if unsafe { IsWindow(window) } != 0 {
                start();
            }
            PENDING.with_borrow_mut(|windows| {
                if let Some(pending) = windows.get_mut(&window) {
                    pending.running = false;
                    if !pending.starts.is_empty() {
                        // SAFETY: destruction removes this queue before dispatch.
                        unsafe { PostMessageW(window, START_PAGE, 0, 0) };
                    }
                }
            });
        }
        return 0;
    }
    if message == WM_NCDESTROY {
        let pending = PENDING.with_borrow_mut(|windows| windows.remove(&window));
        drop(pending);
        // SAFETY: this is the same callback registered on the window.
        unsafe { RemoveWindowSubclass(window, Some(window_proc), 0) };
    }
    // SAFETY: passes the original event along the subclass chain.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_page_has_its_own_origin_and_refuses_other_origins() {
        let first = Origin::new();
        let second = Origin::new();
        let entry = "plugin://localhost/panel.html";
        assert!(first.allows(&first.to_webview(entry).unwrap()));
        assert!(!first.allows(&second.to_webview(entry).unwrap()));
        assert!(!first.allows(&format!("{}.example.org/panel.html", first.mapped)));
        assert!(!first.allows(&format!("{}/%2e%2e/secret", first.mapped)));
    }

    #[test]
    #[ignore = "requires the installed Edge WebView2 runtime and a desktop session"]
    fn webview_loads_the_package_and_keeps_other_requests_off_the_network() {
        use std::{borrow::Cow, net::TcpListener, ptr::null_mut, sync::mpsc, time::Instant};

        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
            TranslateMessage, WS_OVERLAPPEDWINDOW,
        };
        use wry::http::Response;

        let _apartment = super::super::files::Apartment::enter().unwrap();
        let class = super::super::wide("STATIC");
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                100,
                100,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        let parent = Parent(NonZeroIsize::new(window as isize).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/blocked", listener.local_addr().unwrap());
        let origin = Origin::new();
        let source = origin.clone();
        let (send, receive) = mpsc::channel();
        let page = format!(
            "<script>fetch('{url}', {{mode:'no-cors'}}).then(\
             () => ipc.postMessage('loaded'), () => ipc.postMessage('blocked'))</script>"
        );
        let view = configure(
            wry::WebViewBuilder::new()
                .with_incognito(true)
                .with_visible(false)
                .with_custom_protocol(origin.name.clone(), move |_, _| {
                    Response::builder()
                        .header("Content-Type", "text/html")
                        .body(Cow::Owned(page.as_bytes().to_vec()))
                        .unwrap()
                })
                .with_ipc_handler(move |request| {
                    if source.allows(&request.uri().to_string()) {
                        let _ = send.send(request.into_body());
                    }
                }),
        )
        .build_as_child(&parent)
        .unwrap();
        load(&view, "plugin://localhost/panel.html", &origin).unwrap();
        let start = Instant::now();
        let reply = loop {
            let mut message = MSG::default();
            unsafe {
                while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            if let Ok(reply) = receive.try_recv() {
                break Some(reply);
            }
            if start.elapsed().as_secs() >= 10 {
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        drop(view);
        unsafe { DestroyWindow(window) };
        assert!(reply.is_some(), "the package page completed a request and sent IPC");
        assert!(
            matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
        );
    }
}
