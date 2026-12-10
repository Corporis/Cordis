//! One GUI process per macOS login. The named Mach port both elects the
//! workspace and queues launches while its first window is still opening.
//!
//! The App Sandbox registers a port only under one of the app's groups
//! (`com.apple.security.application-groups`, `<TEAMID>.Roy-Kid.Cordis`):
//! the port is named in the first. A build that is not sandboxed — `cargo
//! run` — has none, and names it as it likes.
use std::ffi::c_void;
use std::ptr;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{
    CFData, CFMessagePort, CFRetained, CFRunLoop, CFString, kCFRunLoopCommonModes,
};
use objc2_foundation::{NSArray, NSString};

use super::{Command, push_command};

/// The port's name outside any app group.
const PORT: &str = "app.cordis.workspace.launch";

pub(crate) struct Instance(CFRetained<CFMessagePort>);

pub(crate) fn claim(host: Option<&str>) -> Result<Option<Instance>, String> {
    let name = app_group().map_or_else(|| PORT.to_owned(), |group| format!("{group}.launch"));
    let name = CFString::from_str(&name);
    // SAFETY: the callback borrows only its CF arguments and uses no context.
    let port = unsafe {
        CFMessagePort::new_local(None, Some(&name), Some(receive), ptr::null_mut(), ptr::null_mut())
    };
    if let Some(port) = port {
        let source = CFMessagePort::new_run_loop_source(None, Some(&port), 0)
            .ok_or("Could not listen for Cordis launches.")?;
        let main = CFRunLoop::main().ok_or("Could not find the main run loop.")?;
        // SAFETY: Core Foundation owns the common-modes constant for the process lifetime.
        main.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
        return Ok(Some(Instance(port)));
    }
    let primary = CFMessagePort::new_remote(None, Some(&name))
        .ok_or("Could not reach the running Cordis workspace.")?;
    let data = host.map(|name| CFData::from_bytes(name.as_bytes()));
    // SAFETY: the optional input is live for this call and no reply is requested.
    let status = unsafe { primary.send_request(0, data.as_deref(), 2., 0., None, ptr::null_mut()) };
    if status != 0 {
        return Err(format!("Could not reopen Cordis (message port status {status})."));
    }
    Ok(None)
}

unsafe extern "C-unwind" fn receive(
    _: *mut CFMessagePort,
    _: i32,
    data: *const CFData,
    _: *mut c_void,
) -> *const CFData {
    // SAFETY: CF supplies a borrowed payload or null for a plain reopen.
    let host = unsafe { data.as_ref() }
        .and_then(|d| String::from_utf8(d.to_vec()).ok())
        .filter(|s| !s.is_empty());
    push_command(Command::Reopen(host));
    ptr::null()
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecTaskCreateFromSelf(allocator: *const c_void) -> *mut c_void;
    fn SecTaskCopyValueForEntitlement(
        task: *mut c_void,
        entitlement: *const CFString,
        error: *mut *mut c_void,
    ) -> *mut c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
}

/// The first app group this process is entitled to, if any.
fn app_group() -> Option<String> {
    // SAFETY: the default allocator; the task is released below.
    let task = unsafe { SecTaskCreateFromSelf(ptr::null()) };
    if task.is_null() {
        return None;
    }
    let key = CFString::from_str("com.apple.security.application-groups");
    // SAFETY: a live task and key; no error is asked for.
    let value = unsafe { SecTaskCopyValueForEntitlement(task, &*key, ptr::null_mut()) };
    // SAFETY: `task` came from a Create call and is not used again.
    unsafe { CFRelease(task) };
    // SAFETY: a Copy call's +1 reference to a CF object, which the
    // `Retained` takes over; every CF object is an Objective-C one.
    let value: Retained<AnyObject> = unsafe { Retained::from_raw(value.cast()) }?;
    let groups = value.downcast::<NSArray>().ok()?;
    groups.firstObject()?.downcast::<NSString>().ok().map(|group| group.to_string())
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.0.invalidate();
    }
}
