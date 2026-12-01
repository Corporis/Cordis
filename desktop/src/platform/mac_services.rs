//! What only a Mac asks of the Apple services: the menu-bar mark, and
//! file writes coordinated with whoever else has the file open.

use std::cell::RefCell;
use std::io;
use std::path::Path;

use block2::RcBlock;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::NSImage;
use objc2_foundation::{NSFileCoordinator, NSFileCoordinatorWritingOptions, NSString, NSURL};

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
    let icon = super::apple_services::symbol(c"tether_desktop_menu_bar_icon_v1")?;
    // SAFETY: the entry point takes nothing and returns a retained NSImage or null.
    unsafe {
        let icon = std::mem::transmute::<
            *mut std::ffi::c_void,
            unsafe extern "C" fn() -> *mut NSImage,
        >(icon);
        Retained::from_raw(icon())
    }
}
