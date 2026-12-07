//! The packaged icon for Explorer, open windows, the tray, and Settings.

use std::ptr::null;
use std::sync::{Arc, OnceLock};

use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HICON, ICON_BIG, ICON_SMALL, IDI_APPLICATION, LoadIconW, SendMessageW, WM_SETICON,
};

const CORDIS_ICON: u16 = 101;
const ICON: &[u8] = include_bytes!("../../../assets/cordis.ico");

pub(super) fn shell_icon() -> HICON {
    // SAFETY: this resource belongs to the running executable. LoadIconW
    // returns a shared handle that lives as long as the module.
    unsafe {
        let icon = LoadIconW(GetModuleHandleW(null()), usize::from(CORDIS_ICON) as *const u16);
        if icon.is_null() { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) } else { icon }
    }
}

pub(crate) fn set_window_icon(window: &gpui::Window) {
    let Some(hwnd) = super::hwnd(window) else { return };
    let icon = shell_icon();
    // SAFETY: this is a live window on its owning thread, and the shared
    // image remains valid after both messages return.
    unsafe {
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icon as isize);
    }
}

pub(crate) fn settings_icon(renderer: gpui::SvgRenderer) -> Option<Arc<gpui::RenderImage>> {
    static IMAGE: OnceLock<Option<Arc<gpui::RenderImage>>> = OnceLock::new();
    // Both sidebar layouts need the icon on their first frame.
    IMAGE
        .get_or_init(|| {
            let icon = gpui::Image::from_bytes(gpui::ImageFormat::Ico, ICON.to_vec());
            match icon.to_image_data(renderer) {
                Ok(image) => Some(image),
                Err(error) => {
                    eprintln!(
                        "cordis-desktop: the Windows Settings icon could not be decoded: {error}"
                    );
                    None
                }
            }
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_icon_has_visible_pixels_and_reuses_the_decoded_image() {
        let renderer = gpui::SvgRenderer::new(Arc::new(()));
        let icon = settings_icon(renderer.clone()).expect("packaged Windows Settings icon");
        let cached = settings_icon(renderer).expect("cached Windows Settings icon");
        assert!(Arc::ptr_eq(&icon, &cached));
        let pixels = icon.as_bytes(0).expect("first icon frame");
        assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] != 0));
    }
}
