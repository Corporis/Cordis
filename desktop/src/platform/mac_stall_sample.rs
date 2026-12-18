//! A stall seen from outside the main thread: its stacks, taken by
//! `/usr/bin/sample` while it lasts — where the main thread is, which a
//! label alone cannot say, and only outside the sandbox, which keeps one
//! process from reading another's — and whether the person is looking at
//! it, as the window server orders the windows.

use std::path::Path;
use std::process::{Child, Command, Stdio};

use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFString, CFType};
use objc2_core_graphics::{
    CGDisplayIsAsleep, CGMainDisplayID, CGSessionCopyCurrentDictionary, CGWindowListCopyWindowInfo,
    CGWindowListOption, kCGNullWindowID, kCGWindowLayer, kCGWindowOwnerPID,
};

/// Seconds of stacks taken: a stall worth seeing lasts this long.
const SECONDS: &str = "2";

/// Starts sampling this process into `into`; the caller waits on it or
/// lets it run. `None` in the sandbox, or when it would not start.
pub(crate) fn sample_stall(into: &Path) -> Option<Child> {
    if std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some() {
        return None;
    }
    let spawned = Command::new("/usr/bin/sample")
        .arg(std::process::id().to_string())
        .arg(SECONDS)
        .arg("-mayDie")
        .arg("-file")
        .arg(into)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    spawned.map_err(|error| eprintln!("cordis-desktop: sample: {error}")).ok()
}

/// Whether the person is looking at this app: its window the frontmost
/// on screen, the screen unlocked and the display awake. The window
/// server's word, which holds whatever this app's main thread last heard.
/// Asked from another thread while the main thread is silent. A locked
/// screen or a sleeping display is nobody waiting, and naps the app.
pub(crate) fn in_front() -> Option<bool> {
    Some(!locked() && !CGDisplayIsAsleep(CGMainDisplayID()) && frontmost_is_ours())
}

/// The session's screen is locked (`CGSSessionScreenIsLocked`, present
/// and true only then).
fn locked() -> bool {
    let Some(session) = CGSessionCopyCurrentDictionary() else { return false };
    let key = CFString::from_static_str("CGSSessionScreenIsLocked");
    // SAFETY: the session's description maps CFString keys to CF values,
    // alive while the description is.
    let value =
        unsafe { session.value(std::ptr::from_ref(&*key).cast()).cast::<CFType>().as_ref() };
    value.and_then(|value| value.downcast_ref::<CFBoolean>()).is_some_and(CFBoolean::as_bool)
}

fn frontmost_is_ours() -> bool {
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(windows) = CGWindowListCopyWindowInfo(options, kCGNullWindowID) else {
        return false;
    };
    // SAFETY: the window server's own constants, alive for the process.
    let (layer, owner) = unsafe { (kCGWindowLayer, kCGWindowOwnerPID) };
    // Front to back: the first window of the ordinary layer is the one in front.
    for index in 0..windows.count() {
        // SAFETY: in bounds; each value is a window's description, alive
        // while `windows` is.
        let item = unsafe { windows.value_at_index(index).cast::<CFType>().as_ref() };
        let Some(window) = item.and_then(|item| item.downcast_ref::<CFDictionary>()) else {
            continue;
        };
        if number(window, layer) != Some(0) {
            continue;
        }
        return number(window, owner) == Some(i64::from(std::process::id()));
    }
    false
}

/// A window description's number under `key`.
fn number(window: &CFDictionary, key: &CFString) -> Option<i64> {
    // SAFETY: a window's description maps CFString keys to CF values,
    // alive while the description is.
    let value = unsafe { window.value(std::ptr::from_ref(key).cast()).cast::<CFType>().as_ref() };
    value?.downcast_ref::<CFNumber>()?.as_i64()
}
