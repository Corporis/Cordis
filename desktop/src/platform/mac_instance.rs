//! One GUI process per macOS login. The named Mach port both elects the
//! workspace and queues launches while its first window is still opening.
use std::ffi::c_void;
use std::ptr;

use objc2_core_foundation::{
    CFData, CFMessagePort, CFRetained, CFRunLoop, CFString, kCFRunLoopCommonModes,
};

use super::{Command, push_command};

pub(crate) struct Instance(CFRetained<CFMessagePort>);

pub(crate) fn claim(host: Option<&str>) -> Result<Option<Instance>, String> {
    let name = CFString::from_str("app.cordis.workspace.launch");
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

impl Drop for Instance {
    fn drop(&mut self) {
        self.0.invalidate();
    }
}
