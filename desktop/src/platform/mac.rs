//! The Mac's own services for the workspace window: its frame fix, the
//! process table, and the files and links it opens. The terminal's child
//! surface is `cordis_view::ChildSurface`.

use std::collections::BTreeSet;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use cordis_desktop_core::quick::Terminate;
use cordis_ui::Chrome;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{
    NSApplication, NSScreen, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
    NSWorkspace,
};
use objc2_foundation::{
    NSNumber, NSPoint, NSRect, NSSize, NSString, NSURL, NSURLIsExcludedFromBackupKey,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub(crate) fn open_external(url: &str) -> bool {
    NSURL::URLWithString(&NSString::from_str(url))
        .is_some_and(|url| NSWorkspace::sharedWorkspace().openURL(&url))
}

/// The Dock icon's badge: the work under way in a terminal, or none.
pub(crate) fn dock_badge(label: Option<&str>) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let tile = objc2_app_kit::NSApplication::sharedApplication(mtm).dockTile();
    let label = label.map(NSString::from_str);
    tile.setBadgeLabel(label.as_deref());
}

fn companion(plugin: &str, raw: &str) -> Option<Retained<objc2_foundation::NSBundle>> {
    use objc2_foundation::NSBundle;
    let url = NSURL::URLWithString(&NSString::from_str(raw))?;
    let app = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url)?;
    let bundle = NSBundle::bundleWithURL(&app)?;
    let owner = bundle
        .objectForInfoDictionaryKey(&NSString::from_str("CordisCompanionPlugin"))?
        .downcast::<NSString>()
        .ok()?;
    (*owner == *NSString::from_str(plugin)).then_some(bundle)
}

/// A companion app explicitly declares which settings it publishes to Cordis.
pub(crate) fn companion_settings(plugin: &str, raw: &str) -> Option<String> {
    use objc2_foundation::{NSData, NSUserDefaults};
    let bundle = companion(plugin, raw)?;
    let domain = bundle.bundleIdentifier()?;
    let key = bundle
        .objectForInfoDictionaryKey(&NSString::from_str("CordisPublicSettingsKey"))?
        .downcast::<NSString>()
        .ok()?;
    let fields = bundle
        .objectForInfoDictionaryKey(&NSString::from_str("CordisPublicSettingsFields"))?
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
        .objectForInfoDictionaryKey(&NSString::from_str("CordisCompanionExecutable"))?
        .downcast::<NSString>()
        .ok()?;
    if !name.to_string().bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    let executable = bundle.URLForAuxiliaryExecutable(&name)?;
    Some(std::path::PathBuf::from(executable.path()?.to_string()))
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

/// Shows `path`, a file or a folder, selected in Finder.
pub(crate) fn reveal_file(path: &str) -> bool {
    if !std::path::Path::new(path).exists() {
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

/// GPUI's content view of `window`.
pub(super) fn content_view(window: &gpui::Window) -> Result<&NSView, String> {
    let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return Err("not an AppKit window".to_owned());
    };
    // SAFETY: GPUI hands out its live content view for as long as the window exists.
    Ok(unsafe { appkit.ns_view.cast().as_ref() })
}

/// Rounds `window`'s corners to `radius`, its blur included. GPUI's blur is
/// a view filling the window's square; a menu is a rounded card, and the
/// square's corners would show the blur where the card is not.
pub fn round_corners(window: &gpui::Window, radius: f32) {
    let Some(native) = content_view(window).ok().and_then(|view| view.window()) else { return };
    let Some(view) = native.contentView() else { return };
    // SAFETY: `NSView` and `CALayer` messages on the window's own content
    // view and its layer, on the main thread, where GPUI opens windows.
    unsafe {
        let _: () = objc2::msg_send![&*view, setWantsLayer: true];
        let layer: *mut AnyObject = objc2::msg_send![&*view, layer];
        if layer.is_null() {
            return;
        }
        let _: () = objc2::msg_send![layer, setCornerRadius: f64::from(radius)];
        let _: () = objc2::msg_send![layer, setMasksToBounds: true];
    }
}

/// Gives `window` a new display link, as GPUI does when the window changes
/// screen: the old link is stopped and one is attached to the layer again.
/// GPUI draws only on its link's updates, so a link that stopped calling
/// leaves the window on its last frame while it keeps hearing input; only a
/// screen or occlusion change would replace it. Main thread only.
pub fn restart_frames(window: &gpui::Window) {
    let Some(native) = content_view(window).ok().and_then(|view| view.window()) else { return };
    let Some(delegate) = native.delegate() else { return };
    let selector = sel!(windowDidChangeScreen:);
    if !objc2_foundation::NSObjectProtocol::respondsToSelector(&*delegate, selector) {
        return;
    }
    eprintln!("cordis-desktop: no frame came after input; restarting the display link");
    // SAFETY: GPUI's window delegate implements `windowDidChangeScreen:` (checked
    // above) and ignores the notification it is passed; this is the main thread.
    unsafe {
        let _: () =
            objc2::msg_send![&*delegate, windowDidChangeScreen: std::ptr::null::<AnyObject>()];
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
        eprintln!("cordis-desktop: place skipped, summoned");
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
        "cordis-desktop: placed {}x{} at {},{}",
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
        eprintln!("cordis-desktop: quit confirmation unavailable");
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
        eprintln!("cordis-desktop: quit confirmation unavailable");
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
    match cordis_desktop_core::quick::terminate(super::close_allowed(), workspace_open(), asking) {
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
    super::mac_quick::remembered_frame(marker).or_else(|| {
        workspace_frame(
            marker,
            NSSize::new(Chrome::WINDOW_WIDTH.into(), Chrome::WINDOW_HEIGHT.into()),
        )
    })
}

pub(super) fn workspace_frame(marker: MainThreadMarker, wanted: NSSize) -> Option<NSRect> {
    let screens = NSScreen::screens(marker);
    if screens.count() == 0 {
        return None;
    }
    // `NSScreen.screens` starts with the menu-bar display.
    let visible = screens.objectAtIndex(0).visibleFrame();
    let width = wanted.width.min(visible.size.width);
    let height = wanted.height.min(visible.size.height);
    Some(NSRect::new(
        NSPoint::new(
            visible.origin.x + (visible.size.width - width).max(0.0) / 2.0,
            visible.origin.y + (visible.size.height - height).max(0.0) / 2.0,
        ),
        NSSize::new(width, height),
    ))
}

/// Runs `work` on the main thread's next turn: after the AppKit callback
/// or GPUI update this is called from has returned.
pub(super) fn later(work: impl FnOnce() + Send + 'static) {
    dispatch2::DispatchQueue::main().exec_async(work);
}

/// [`later`], after `delay`.
pub(super) fn later_by(delay: std::time::Duration, work: impl FnOnce() + Send + 'static) {
    let when = dispatch2::DispatchTime::try_from(delay).unwrap_or(dispatch2::DispatchTime::NOW);
    if dispatch2::DispatchQueue::main().after(when, work).is_err() {
        eprintln!("cordis-desktop: a delay of {delay:?} could not be set");
    }
}

/// The program in front of a local shell (`LocalForeground.command`).
/// `None` while the prompt waits, or when the process table cannot say.
pub fn foreground_command(shell: Option<u32>) -> Option<String> {
    let shell_pid = shell?;
    let info = process(shell_pid)?;
    let group = if info.pbi_pgid == 0 { shell_pid } else { info.pbi_pgid };
    let leader = process(info.e_tpgid).map(|leader| name(&leader));
    cordis_desktop_core::foreground::picked(group, info.e_tpgid, leader.as_deref())
}

/// Whether a local shell waits at its prompt with nothing in front of it.
/// `None` when the process table cannot say.
pub fn shell_waits(shell: Option<u32>) -> Option<bool> {
    let shell_pid = shell?;
    let info = process(shell_pid)?;
    let group = if info.pbi_pgid == 0 { shell_pid } else { info.pbi_pgid };
    Some(cordis_desktop_core::foreground::shell_in_front(group, info.e_tpgid))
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
        let shell =
            cordis_core::Local::running(cordis_core::local_shell::Command::shell("/bin/zsh"));
        let session = runtime.block_on(shell.open()).unwrap();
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
        session.send(&cordis_core::terminal::Input::Paste("sleep 5\r".into())).unwrap();
        assert!(until(Some(false)), "sleep in front");
        session.close_in_place();
        assert_eq!(super::shell_waits(None), None);
    }

    #[test]
    fn a_link_is_not_opened_through() {
        let dir = std::env::temp_dir().join(format!("cordis-no-follow-{}", uuid::Uuid::new_v4()));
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
