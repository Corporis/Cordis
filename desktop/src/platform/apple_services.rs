//! The Apple services (`apple/`), loaded from the library the app build
//! embeds: one JSON entry point, on a Mac and an iPhone alike. A Mac's
//! bundle keeps it in `Contents/Frameworks` as a dylib; an iPhone's flat
//! bundle keeps it in `Frameworks` beside the executable as a framework,
//! the only form the App Store takes a library in there.

use std::ffi::{CStr, CString, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::OnceLock;

use serde_json::Value;

type Call = unsafe extern "C" fn(*const c_char) -> *mut c_char;

struct Services {
    handle: usize,
    call: Call,
}

static SERVICE: OnceLock<Option<Services>> = OnceLock::new();

/// Loads the services now: a Shortcut's action is one of their types, and
/// the system looks it up by name as soon as the app has launched for it
/// (Decisions/0037), before anything here has asked them anything.
pub fn load_apple_services() {
    let _ = SERVICE.get_or_init(load);
}

/// One request to the services; `None` when this build carries none.
pub fn apple_service(request: &Value) -> Option<Result<Value, String>> {
    let services = SERVICE.get_or_init(load).as_ref()?;
    Some(invoke(services.call, request))
}

/// Another entry point of the same library, by its C name.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(super) fn symbol(name: &CStr) -> Option<*mut c_void> {
    let services = SERVICE.get_or_init(load).as_ref()?;
    // SAFETY: the handle is the library `load` opened, never closed.
    let symbol = unsafe { libc::dlsym(services.handle as *mut c_void, name.as_ptr()) };
    (!symbol.is_null()).then_some(symbol)
}

/// Where the build put the library.
fn library() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let folder = executable.parent()?;
    if cfg!(target_os = "ios") {
        let framework = folder.join("Frameworks/CordisDesktopServices.framework");
        Some(framework.join("CordisDesktopServices"))
    } else {
        Some(folder.parent()?.join("Frameworks/libCordisDesktopServices.dylib"))
    }
}

fn load() -> Option<Services> {
    let path = library().filter(|path| path.is_file())?;
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    // The versioned entry point belongs to the library sealed in our app bundle.
    unsafe {
        let handle = libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if handle.is_null() {
            eprintln!("cordis-desktop: could not load Apple services");
            return None;
        }
        let symbol = libc::dlsym(handle, c"cordis_desktop_services_v1".as_ptr());
        if symbol.is_null() {
            libc::dlclose(handle);
            return None;
        }
        Some(Services {
            handle: handle as usize,
            call: std::mem::transmute::<*mut c_void, Call>(symbol),
        })
    }
}

fn invoke(call: Call, request: &Value) -> Result<Value, String> {
    let input = CString::new(request.to_string()).map_err(|error| error.to_string())?;
    // The ABI accepts a borrowed C string and returns a strdup allocation.
    let output = unsafe { call(input.as_ptr()) };
    if output.is_null() {
        return Err("Apple services did not answer.".into());
    }
    let response = unsafe {
        let parsed = serde_json::from_slice::<Value>(CStr::from_ptr(output).to_bytes());
        libc::free(output.cast());
        parsed
    }
    .map_err(|_| "Apple services returned an invalid response.".to_owned())?;
    if let Some(error) = response["error"].as_str() {
        Err(error.to_owned())
    } else {
        Ok(response["value"].clone())
    }
}
