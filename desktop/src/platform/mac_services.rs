//! GPUI loads the Apple service backend embedded by the application build.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::OnceLock;

use block2::RcBlock;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::NSImage;
use objc2_foundation::{NSFileCoordinator, NSFileCoordinatorWritingOptions, NSString, NSURL};
use serde_json::Value;

type Call = unsafe extern "C" fn(*const c_char) -> *mut c_char;
type Icon = unsafe extern "C" fn() -> *mut NSImage;

struct Services {
    call: Call,
    icon: Option<Icon>,
}

static SERVICE: OnceLock<Option<Services>> = OnceLock::new();

pub fn apple_service(request: &Value) -> Option<Result<Value, String>> {
    let services = SERVICE.get_or_init(load).as_ref()?;
    Some(invoke(services.call, request))
}

pub(crate) fn coordinate_file_write<T>(
    path: &Path,
    write: impl Fn(&Path) -> io::Result<T>,
) -> Result<T, String> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let result = RefCell::new(None);
    let accessor = RcBlock::new(|url: std::ptr::NonNull<NSURL>| {
        // Foundation provides a live URL for the duration of the accessor.
        let url = unsafe { url.as_ref() };
        let written = url
            .path()
            .ok_or_else(|| io::Error::other("Missing coordinated document path."))
            .and_then(|path| write(Path::new(&path.to_string())));
        *result.borrow_mut() = Some(written);
    });
    let mut error = None;
    NSFileCoordinator::new().coordinateWritingItemAtURL_options_error_byAccessor(
        &url,
        NSFileCoordinatorWritingOptions::empty(),
        Some(&mut error),
        &accessor,
    );
    drop(accessor);
    if let Some(error) = error {
        return Err(error.localizedDescription().to_string());
    }
    result.into_inner().ok_or("The document could not be coordinated.")?.map_err(|e| e.to_string())
}

pub(crate) fn menu_bar_icon(_main: MainThreadMarker) -> Option<Retained<NSImage>> {
    let icon = SERVICE.get_or_init(load).as_ref()?.icon?;
    // SAFETY: The C entry point returns a retained NSImage or null.
    unsafe { Retained::from_raw(icon()) }
}

fn load() -> Option<Services> {
    let executable = std::env::current_exe().ok()?;
    let path = executable.parent()?.parent()?.join("Frameworks/libTetherDesktopServices.dylib");
    if !path.is_file() {
        return None;
    }
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    // The versioned entry point belongs to the library sealed in our app bundle.
    unsafe {
        let handle = libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if handle.is_null() {
            eprintln!("tether-desktop: could not load Apple services");
            return None;
        }
        let symbol = libc::dlsym(handle, c"tether_desktop_services_v1".as_ptr());
        if symbol.is_null() {
            libc::dlclose(handle);
            return None;
        }
        let icon = libc::dlsym(handle, c"tether_desktop_menu_bar_icon_v1".as_ptr());
        Some(Services {
            call: std::mem::transmute::<*mut libc::c_void, Call>(symbol),
            icon: (!icon.is_null()).then(|| std::mem::transmute::<*mut libc::c_void, Icon>(icon)),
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
