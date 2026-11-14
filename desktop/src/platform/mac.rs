//! The terminal's child surface on a Mac, and the window frame fix.
//!
//! The surface is a `CAMetalLayer` added as a sublayer of GPUI's own layer.
//! A layer takes no events, so keys and the pointer still reach GPUI, and
//! the layer sits above GPUI's drawing only inside the terminal rect, which
//! the chrome leaves empty. The host picker is the exception: it is drawn
//! over that rect, so the layer leaves a hole there.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{
    NSApplication, NSScreen, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
    NSWorkspace,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGMutablePath, CGPath};
use objc2_foundation::{
    NSNumber, NSPoint, NSRect, NSSize, NSString, NSURL, NSURLIsExcludedFromBackupKey,
};
use objc2_quartz_core::{CALayer, CAMetalLayer, CAShapeLayer, CATransaction, kCAFillRuleEvenOdd};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tether_desktop::quick::Terminate;
use tether_ui::{Chrome, Rect};

pub(crate) fn open_external(url: &str) -> bool {
    NSURL::URLWithString(&NSString::from_str(url))
        .is_some_and(|url| NSWorkspace::sharedWorkspace().openURL(&url))
}

fn companion(plugin: &str, raw: &str) -> Option<Retained<objc2_foundation::NSBundle>> {
    use objc2_foundation::NSBundle;
    let url = NSURL::URLWithString(&NSString::from_str(raw))?;
    let app = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url)?;
    let bundle = NSBundle::bundleWithURL(&app)?;
    let owner = bundle
        .objectForInfoDictionaryKey(&NSString::from_str("TetherCompanionPlugin"))?
        .downcast::<NSString>()
        .ok()?;
    (*owner == *NSString::from_str(plugin)).then_some(bundle)
}

/// A companion app explicitly declares which settings it publishes to Tether.
pub(crate) fn companion_settings(plugin: &str, raw: &str) -> Option<String> {
    use objc2_foundation::{NSData, NSUserDefaults};
    let bundle = companion(plugin, raw)?;
    let domain = bundle.bundleIdentifier()?;
    let key = bundle
        .objectForInfoDictionaryKey(&NSString::from_str("TetherPublicSettingsKey"))?
        .downcast::<NSString>()
        .ok()?;
    let fields = bundle
        .objectForInfoDictionaryKey(&NSString::from_str("TetherPublicSettingsFields"))?
        .downcast::<objc2_foundation::NSArray>()
        .ok()?;
    objc2_core_foundation::CFPreferencesAppSynchronize((*domain).as_ref());
    let values = NSUserDefaults::standardUserDefaults().persistentDomainForName(&domain)?;
    let data = values.objectForKey(&key)?.downcast::<NSData>().ok()?;
    if data.length() > 64 * 1024 {
        return None;
    }
    let mut values: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(&data.to_vec()).ok()?;
    let fields: BTreeSet<_> = fields
        .to_vec()
        .into_iter()
        .filter_map(|field| field.downcast::<NSString>().ok())
        .map(|field| field.to_string())
        .collect();
    values.retain(|key, _| fields.contains(key));
    Some(serde_json::Value::Object(values).to_string())
}

pub(crate) fn companion_service(plugin: &str, raw: &str) -> Option<std::path::PathBuf> {
    let bundle = companion(plugin, raw)?;
    let name = bundle
        .objectForInfoDictionaryKey(&NSString::from_str("TetherCompanionExecutable"))?
        .downcast::<NSString>()
        .ok()?;
    if !name.to_string().bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    let executable = bundle.URLForAuxiliaryExecutable(&name)?;
    Some(std::path::PathBuf::from(executable.path()?.to_string()))
}

/// Shows a folder in Finder.
/// This account's own temporary directory (`_CS_DARWIN_USER_TEMP_DIR`),
/// closed to other accounts, unlike the shared `/tmp`.
pub(crate) fn account_temporary() -> std::io::Result<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buffer = [0u8; libc::PATH_MAX as usize];
    // SAFETY: `confstr` writes at most `buffer.len()` bytes, the NUL included.
    let length = unsafe {
        libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, buffer.as_mut_ptr().cast(), buffer.len())
    };
    if length == 0 || length > buffer.len() {
        return Err(std::io::Error::other("This account has no temporary directory."));
    }
    Ok(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(&buffer[..length - 1])))
}

/// Opens `path` as `options` say, refusing a symbolic link in its last
/// component rather than following it (`O_NOFOLLOW`).
pub(crate) fn open_no_follow(
    options: &mut std::fs::OpenOptions,
    path: &std::path::Path,
) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    options.custom_flags(libc::O_NOFOLLOW).open(path)
}

pub(crate) fn open_folder(path: &std::path::Path) -> bool {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    path.is_dir() && NSWorkspace::sharedWorkspace().openURL(&url)
}

pub(crate) fn reveal_file(path: &str) -> bool {
    if !std::path::Path::new(path).is_file() {
        return false;
    }
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    NSWorkspace::sharedWorkspace()
        .activateFileViewerSelectingURLs(&objc2_foundation::NSArray::from_retained_slice(&[url]));
    true
}

pub fn exclude_from_backup(path: &std::path::Path) -> Result<(), String> {
    let path = NSString::from_str(&path.to_string_lossy());
    let url = NSURL::fileURLWithPath_isDirectory(&path, true);
    let value = NSNumber::numberWithBool(true);
    // This resource key takes an NSNumber containing a boolean.
    unsafe { url.setResourceValue_forKey_error(Some(value.as_ref()), NSURLIsExcludedFromBackupKey) }
        .map_err(|error| error.localizedDescription().to_string())
}

/// The system asks for an opaque window: Reduce Transparency, or Increase
/// Contrast (`accessibilityReduceTransparency`, `colorSchemeContrast`).
pub fn opaque_required() -> bool {
    let workspace = NSWorkspace::sharedWorkspace();
    // SAFETY: both are `BOOL` properties of `NSWorkspace`, readable on any thread.
    let (reduce, contrast): (bool, bool) = unsafe {
        (
            objc2::msg_send![&*workspace, accessibilityDisplayShouldReduceTransparency],
            objc2::msg_send![&*workspace, accessibilityDisplayShouldIncreaseContrast],
        )
    };
    reduce || contrast
}

pub struct TerminalLayer {
    layer: Retained<CAMetalLayer>,
    parent: Retained<CALayer>,
    preedit: super::mac_preedit::Preedit,
    placement: Cell<Option<Placement>>,
    mask: Cell<Option<(CGRect, CGRect)>>,
    /// Drawn over glass: the window shows through the grid's background.
    translucent: Cell<bool>,
}

#[derive(Clone, Copy, PartialEq)]
struct Placement {
    frame: CGRect,
    scale: f64,
    hidden: bool,
}

impl TerminalLayer {
    /// Main thread only, which is where GPUI calls render.
    pub fn attach(window: &gpui::Window) -> Result<Self, String> {
        MainThreadMarker::new().ok_or("terminal layer off the main thread")?;
        let view = content_view(window)?;
        let parent = view.layer().ok_or("GPUI view has no layer")?;
        let layer = CAMetalLayer::new();
        layer.setOpaque(true);
        layer.setHidden(true);
        parent.addSublayer(&layer);
        let preedit = super::mac_preedit::Preedit::new(&layer);
        Ok(Self {
            layer,
            parent,
            preedit,
            placement: Cell::new(None),
            mask: Cell::new(None),
            translucent: Cell::new(false),
        })
    }

    /// Glass shows through the grid's background, or the layer is opaque.
    pub fn set_translucent(&self, translucent: bool) {
        if self.translucent.replace(translucent) == translucent {
            return;
        }
        self.layer.setOpaque(!translucent && self.mask.get().is_none());
    }

    /// The `CAMetalLayer` pointer `RenderSurface::from_metal_layer` takes.
    /// Retained here until this value drops, after the surface is closed.
    pub fn handle(&self) -> u64 {
        Retained::as_ptr(&self.layer) as u64
    }

    pub fn prepare_draw(&self) {
        // Surface configuration can disable this. Acquiring a drawable must
        // be allowed to return when the compositor has none.
        self.layer.setAllowsNextDrawableTimeout(true);
        if self.mask.get().is_some() && self.layer.isOpaque() {
            self.layer.setOpaque(false);
        }
    }

    /// `rect` is in points from the top left of the content view.
    pub fn place(&self, rect: Rect, scale: f32, visible: bool) {
        let bounds = self.parent.bounds();
        let y = if self.parent.isGeometryFlipped() {
            rect.y as f64
        } else {
            bounds.size.height - (rect.y + rect.height) as f64
        };
        let frame = CGRect::new(
            CGPoint::new(rect.x as f64, y),
            CGSize::new(rect.width as f64, rect.height as f64),
        );
        let next = Placement {
            frame,
            scale: f64::from(scale),
            hidden: !visible || rect.width <= 0.0 || rect.height <= 0.0,
        };
        let previous = self.placement.get();
        if previous == Some(next) {
            return;
        }
        CATransaction::begin();
        // A layer animates every property change by default; the terminal should not slide.
        CATransaction::setDisableActions(true);
        if previous.is_none_or(|old| old.frame != next.frame) {
            self.layer.setFrame(next.frame);
        }
        if previous.is_none_or(|old| old.scale != next.scale) {
            self.layer.setContentsScale(next.scale);
        }
        if previous.is_none_or(|old| old.hidden != next.hidden) {
            self.layer.setHidden(next.hidden);
        }
        CATransaction::commit();
        self.placement.set(Some(next));
    }

    /// `hole` is in the same top-left points as [`Self::place`]. `None` lets
    /// the surface cover its whole frame again.
    pub fn reveal(&self, terminal: Rect, hole: Option<Rect>) {
        let next = hole.and_then(|hole| {
            let bounds = self.layer.bounds();
            local_hole(terminal, hole, bounds.size.height, self.layer.isGeometryFlipped())
                .map(|local| (bounds, local))
        });
        if self.mask.get() == next {
            return;
        }
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.mask.set(next);
        let Some((bounds, local)) = next else {
            // SAFETY: clearing the mask leaves no layer cycle.
            unsafe { self.layer.setMask(None) };
            self.layer.setOpaque(!self.translucent.get());
            CATransaction::commit();
            return;
        };
        let path = CGMutablePath::new();
        // SAFETY: both rects are finite, the path is the one just created, and a
        // mutable path is a path.
        let drawn = unsafe {
            CGMutablePath::add_rect(Some(&path), std::ptr::null(), bounds);
            CGMutablePath::add_rect(Some(&path), std::ptr::null(), local);
            &*std::ptr::from_ref(&*path).cast::<CGPath>()
        };
        let mask = CAShapeLayer::new();
        mask.setFrame(bounds);
        // SAFETY: the fill-rule constant is a process-lifetime string.
        mask.setFillRule(unsafe { kCAFillRuleEvenOdd });
        mask.setPath(Some(drawn));
        self.layer.setOpaque(false);
        // SAFETY: `mask` is a fresh layer, not already in this tree.
        unsafe { self.layer.setMask(Some(&mask)) };
        CATransaction::commit();
    }
    /// The input method's composing text at `caret`, in this terminal's
    /// points from its top left. Empty hides it.
    pub fn preedit(&self, marked: &str, caret: Rect, row: f32, scale: f32) {
        self.preedit.show(&self.layer, marked, caret, row, scale);
    }

    pub fn hide(&self) {
        if let Some(mut placement) = self.placement.get() {
            if placement.hidden {
                return;
            }
            placement.hidden = true;
            self.placement.set(Some(placement));
        }
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.layer.setHidden(true);
        CATransaction::commit();
    }
}

/// GPUI's content view of `window`.
pub(super) fn content_view(window: &gpui::Window) -> Result<&NSView, String> {
    let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return Err("not an AppKit window".to_owned());
    };
    // SAFETY: GPUI hands out its live content view for as long as the window exists.
    Ok(unsafe { appkit.ns_view.cast().as_ref() })
}

impl Drop for TerminalLayer {
    fn drop(&mut self) {
        self.layer.removeFromSuperlayer();
    }
}

/// Puts the window back where it was left, or on the menu-bar display at
/// the workspace size when it was never placed or that display is gone.
///
/// GPUI's first server window for an unbundled binary is a ~100pt sliver,
/// and `setFrame` updates `NSWindow.frame` without replacing it. Ordering
/// out drops the server window; the next order-front makes one from the
/// frame set here. Activation can collapse that frame again when another
/// app is fullscreen on the display under the pointer, so the frame is put
/// back on the next turn, and again once finish-launching has run.
pub fn place_window(title: &str) {
    // A summon already put the window on the pointer's display.
    if super::mac_quick::is_summoned() {
        eprintln!("tether-desktop: place skipped, summoned");
        return;
    }
    let Some(marker) = MainThreadMarker::new() else {
        return;
    };
    let Some(frame) = launch_frame(marker) else {
        return;
    };
    let app = NSApplication::sharedApplication(marker);
    let mut placed = false;
    for window in app.windows().iter() {
        if window.title().to_string() != title {
            continue;
        }
        super::mac_quick::prepare(&window);
        window.setRestorable(false);
        // A remembered sliver would be applied again at the end of launching.
        // The frame is kept in the preferences instead (`launch_frame`).
        let _ = window.setFrameAutosaveName(&NSString::from_str(""));
        show_workspace(&window, frame);
        placed = true;
    }
    if !placed {
        return;
    }
    app.unhideWithoutActivation();
    later(repair_after_activate);
}

/// A new style mask, with the keyboard left where it was. AppKit rebuilds the
/// frame view for some masks and gives first responder to the window; the
/// input method's context goes with it, and text from Pinyin or Kana never
/// arrives.
pub(crate) fn restyle(window: &NSWindow, mask: NSWindowStyleMask) {
    let responder = window.firstResponder();
    window.setStyleMask(mask);
    if let Some(responder) = responder {
        window.makeFirstResponder(Some(&responder));
    }
}

/// Replaces the server window. `setFrame` on the first one leaves the
/// ~100pt sliver, and joining a fullscreen Space does the same. An
/// auxiliary window keeps its size on that Space.
fn show_workspace(window: &NSWindow, frame: NSRect) {
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::FullScreenPrimary
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    window.setLevel(super::mac_quick::resting_level());
    window.orderOut(None);
    let mask = window.styleMask();
    let mut bare = mask;
    bare.remove(NSWindowStyleMask::Titled);
    restyle(window, bare);
    window.setFrame_display(frame, true);
    restyle(window, mask);
    window.setFrame_display(frame, true);
    window.orderFrontRegardless();
    window.makeKeyWindow();
    let got = window.frame();
    eprintln!(
        "tether-desktop: placed {}x{} at {},{}",
        got.size.width, got.size.height, got.origin.x, got.origin.y
    );
}

/// Drops the first server window on a later turn. `setFrame` reports the
/// workspace size while that window is still the ~100pt sliver, so this
/// does not trust the reported frame.
pub fn repair_window(title: &str) {
    if super::mac_quick::is_summoned() {
        return;
    }
    let Some(marker) = MainThreadMarker::new() else {
        return;
    };
    let Some(intended) = launch_frame(marker) else {
        return;
    };
    let app = NSApplication::sharedApplication(marker);
    for window in app.windows().iter() {
        if window.title().to_string() != title {
            continue;
        }
        // Ordering the window out under a sheet orphans the sheet, and
        // whoever asked the question waits on it for good.
        if window.attachedSheet().is_some() {
            continue;
        }
        show_workspace(&window, intended);
    }
}

static WORKSPACE_TITLE: OnceLock<String> = OnceLock::new();

/// No quit is held, one is held until the question is answered, or its
/// answer is on its way to AppKit.
const IDLE: u8 = 0;
const HELD: u8 = 1;
const ANSWERING: u8 = 2;

static TERMINATE: AtomicU8 = AtomicU8::new(IDLE);

type Reopen = unsafe extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject, Bool) -> Bool;

static REOPEN: OnceLock<Reopen> = OnceLock::new();

/// Dock Quit and the application menu call `terminate` on GPUI's delegate,
/// which otherwise exits at once. The question is asked on the next turn.
/// The same delegate hears a Dock click only when no window is visible;
/// `should_handle_reopen` hears the rest.
pub fn install_quit_guard(title: &str) {
    let _ = WORKSPACE_TITLE.set(title.to_owned());
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let Some(class) = AnyClass::get(c"GPUIApplicationDelegate") else {
        INSTALLED.store(false, Ordering::SeqCst);
        eprintln!("tether-desktop: quit confirmation unavailable");
        return;
    };
    if let Some(method) =
        class.instance_method(sel!(applicationShouldHandleReopen:hasVisibleWindows:))
    {
        // SAFETY: both implementations take the receiver, the selector, the
        // application and a BOOL, and return a BOOL. Main thread, during launch.
        unsafe {
            let ours = std::mem::transmute::<Reopen, Imp>(should_handle_reopen);
            let original = std::mem::transmute::<Imp, Reopen>(method.implementation());
            if REOPEN.set(original).is_ok() {
                method.set_implementation(ours);
            }
        }
    }
    // SAFETY: the function matches `applicationShouldTerminate:` — receiver,
    // selector, the application — and returns `NSUInteger`. Added only when
    // the class has no such method, so GPUI's own methods stay as they are.
    let added = unsafe {
        let imp = std::mem::transmute::<
            unsafe extern "C-unwind" fn(&AnyObject, Sel, &AnyObject) -> usize,
            Imp,
        >(application_should_terminate);
        objc2::ffi::class_addMethod(
            std::ptr::from_ref(class).cast_mut(),
            sel!(applicationShouldTerminate:),
            imp,
            c"Q@:@".as_ptr(),
        )
    };
    if !added.as_bool() && class.instance_method(sel!(applicationShouldTerminate:)).is_none() {
        INSTALLED.store(false, Ordering::SeqCst);
        eprintln!("tether-desktop: quit confirmation unavailable");
    }
}

/// `NSTerminateNow` once this quit was confirmed, or when no workspace
/// window exists to ask about. Otherwise `NSTerminateLater`, and the
/// question is asked on the next turn: cancelling first would cancel the
/// logout or restart that asked. `answer_terminate` gives AppKit the answer.
///
/// SAFETY: invoked by AppKit on the main thread as the delegate method.
unsafe extern "C-unwind" fn application_should_terminate(
    _this: &AnyObject,
    _cmd: Sel,
    _app: &AnyObject,
) -> usize {
    const NOW: usize = 1;
    const LATER: usize = 2;
    let asking = TERMINATE.load(Ordering::SeqCst) != IDLE;
    match tether_desktop::quick::terminate(super::close_allowed(), workspace_open(), asking) {
        Terminate::Now => {
            super::mac_quick::keep_frame();
            NOW
        }
        Terminate::Ask => {
            TERMINATE.store(HELD, Ordering::SeqCst);
            later(post_quit);
            LATER
        }
        Terminate::Wait => LATER,
    }
}

fn post_quit() {
    super::push_command(super::Command::Quit);
}

/// Answers the quit AppKit is holding, once. `false` when none is held and
/// the caller quits by itself.
///
/// The answer goes on the next turn: a yes runs GPUI's quit observers,
/// which cannot run inside the update this is called from.
pub fn answer_terminate(quit: bool) -> bool {
    if TERMINATE.compare_exchange(HELD, ANSWERING, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return false;
    }
    if quit {
        super::mac_quick::keep_frame();
    }
    later(if quit { reply_quit } else { reply_stay });
    true
}

fn reply_quit() {
    reply(true);
}

fn reply_stay() {
    reply(false);
}

fn reply(quit: bool) {
    TERMINATE.store(IDLE, Ordering::SeqCst);
    if let Some(marker) = MainThreadMarker::new() {
        NSApplication::sharedApplication(marker).replyToApplicationShouldTerminate(quit);
    }
}

/// GPUI's own answer first: with no window visible it reveals. With one
/// visible — Settings, after Hide — it does nothing, so the hidden workspace
/// window is brought back here, on the next turn.
///
/// SAFETY: invoked by AppKit on the main thread as the delegate method.
unsafe extern "C-unwind" fn should_handle_reopen(
    this: &AnyObject,
    cmd: Sel,
    app: *mut AnyObject,
    visible: Bool,
) -> Bool {
    let answer = match REOPEN.get() {
        // SAFETY: GPUI's implementation of this selector, called as AppKit would.
        Some(original) => unsafe { original(this, cmd, app, visible) },
        None => Bool::YES,
    };
    if visible.as_bool() {
        later(super::mac_quick::reveal_hidden);
    }
    answer
}

fn repair_after_activate() {
    let Some(title) = WORKSPACE_TITLE.get() else { return };
    repair_window(title);
}

fn workspace_open() -> bool {
    let (Some(title), Some(marker)) = (WORKSPACE_TITLE.get(), MainThreadMarker::new()) else {
        return false;
    };
    NSApplication::sharedApplication(marker)
        .windows()
        .iter()
        .any(|window| window.title().to_string() == *title)
}

fn launch_frame(marker: MainThreadMarker) -> Option<NSRect> {
    super::mac_quick::remembered_frame(marker).or_else(|| workspace_frame(marker))
}

pub(super) fn workspace_frame(marker: MainThreadMarker) -> Option<NSRect> {
    let screens = NSScreen::screens(marker);
    if screens.count() == 0 {
        return None;
    }
    // `NSScreen.screens` starts with the menu-bar display.
    let visible = screens.objectAtIndex(0).visibleFrame();
    let width = f64::from(Chrome::WINDOW_WIDTH);
    let height = f64::from(Chrome::WINDOW_HEIGHT);
    Some(NSRect::new(
        NSPoint::new(
            visible.origin.x + (visible.size.width - width).max(0.0) / 2.0,
            visible.origin.y + (visible.size.height - height).max(0.0) / 2.0,
        ),
        NSSize::new(width, height),
    ))
}

/// The part of `hole` that lies on `terminal`, in the layer's own points.
/// A point of slack, so a device-pixel border does not leave a sliver of
/// terminal over the picker's edge.
fn local_hole(terminal: Rect, hole: Rect, layer_height: f64, flipped: bool) -> Option<CGRect> {
    const PAD: f32 = 1.0;
    let hole = Rect {
        x: hole.x - PAD,
        y: hole.y - PAD,
        width: hole.width + PAD * 2.0,
        height: hole.height + PAD * 2.0,
    };
    let x0 = terminal.x.max(hole.x);
    let y0 = terminal.y.max(hole.y);
    let x1 = (terminal.x + terminal.width).min(hole.x + hole.width);
    let y1 = (terminal.y + terminal.height).min(hole.y + hole.height);
    let width = x1 - x0;
    let height = y1 - y0;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let from_top = f64::from(y0 - terminal.y);
    let h = f64::from(height);
    let y = if flipped { from_top } else { layer_height - (from_top + h) };
    Some(CGRect::new(CGPoint::new(f64::from(x0 - terminal.x), y), CGSize::new(f64::from(width), h)))
}

/// Runs `work` on the main thread's next turn: after the AppKit callback
/// or GPUI update this is called from has returned.
pub(super) fn later(work: impl FnOnce() + Send + 'static) {
    dispatch2::DispatchQueue::main().exec_async(work);
}

/// The program in front of a local shell (`LocalForeground.command`).
/// `None` while the prompt waits, or when the process table cannot say.
pub fn foreground_command(shell: Option<u32>) -> Option<String> {
    let shell_pid = shell?;
    let info = process(shell_pid)?;
    let group = if info.pbi_pgid == 0 { shell_pid } else { info.pbi_pgid };
    let leader = process(info.e_tpgid).map(|leader| name(&leader));
    tether_desktop::foreground::picked(group, info.e_tpgid, leader.as_deref())
}

/// Whether a local shell waits at its prompt with nothing in front of it.
/// `None` when the process table cannot say.
pub fn shell_waits(shell: Option<u32>) -> Option<bool> {
    let shell_pid = shell?;
    let info = process(shell_pid)?;
    let group = if info.pbi_pgid == 0 { shell_pid } else { info.pbi_pgid };
    Some(tether_desktop::foreground::shell_in_front(group, info.e_tpgid))
}

fn process(pid: u32) -> Option<libc::proc_bsdinfo> {
    if pid == 0 {
        return None;
    }
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: `info` is a writable buffer of exactly `size` bytes.
    let wrote = unsafe {
        libc::proc_pidinfo(pid as i32, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size)
    };
    // SAFETY: a full-size write initialised the struct.
    (wrote == size).then(|| unsafe { info.assume_init() })
}

/// The registered name, or the command name when there is none.
fn name(info: &libc::proc_bsdinfo) -> String {
    let text = |bytes: &[libc::c_char]| {
        let bytes: Vec<u8> = bytes.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let registered = text(&info.pbi_name);
    if registered.is_empty() { text(&info.pbi_comm) } else { registered }
}

#[cfg(test)]
mod tests {
    /// A real shell on a real terminal: at rest it waits; with `sleep` in
    /// front it does not, and a plugin's line would be `sleep`'s input.
    #[test]
    fn a_shell_with_a_program_in_front_does_not_wait() {
        use std::time::{Duration, Instant};
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let session = runtime
            .block_on(tether_ffi::open_local(tether_ffi::LocalShell {
                directory: None,
                term: "xterm-256color".into(),
                columns: 80,
                rows: 24,
                scrollback_lines: 100,
                shell: Some("/bin/zsh".into()),
                history: None,
            }))
            .unwrap();
        let pid = session.local_process_id();
        let until = |want: Option<bool>| {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(5) {
                if super::shell_waits(pid) == want {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        };
        assert!(until(Some(true)), "the shell at rest");
        session.send(tether_ffi::TerminalInput::Paste { text: "sleep 5\r".into() }).unwrap();
        assert!(until(Some(false)), "sleep in front");
        session.close();
        assert_eq!(super::shell_waits(None), None);
    }

    #[test]
    fn previews_are_under_this_accounts_own_temporary_directory() {
        use std::os::unix::fs::MetadataExt;
        let temporary = super::account_temporary().unwrap();
        assert!(temporary.starts_with("/var/folders") || temporary.starts_with("/private/var"));
        let info = std::fs::metadata(&temporary).unwrap();
        // SAFETY: `getuid` has no preconditions.
        assert_eq!(info.uid(), unsafe { libc::getuid() });
        assert_eq!(info.mode() & 0o077, 0);
    }

    #[test]
    fn a_link_is_not_opened_through() {
        let dir = std::env::temp_dir().join(format!("tether-no-follow-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("file"), "kept").unwrap();
        std::os::unix::fs::symlink(dir.join("file"), dir.join("link")).unwrap();
        let mut read = std::fs::OpenOptions::new();
        read.read(true);
        assert!(super::open_no_follow(&mut read, &dir.join("file")).is_ok());
        assert!(super::open_no_follow(&mut read, &dir.join("link")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
