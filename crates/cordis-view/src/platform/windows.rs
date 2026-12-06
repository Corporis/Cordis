//! The terminal's child surface on Windows.
//!
//! The surface is a child window of GPUI's, presented through
//! DirectComposition. A window would take the pointer and the keys from
//! GPUI; this one is disabled and answers every hit test as transparent, so
//! input reaches GPUI as it does over a Mac's layer, and the view handles it
//! there. A child window covers whatever GPUI draws under it, so where the
//! host draws over the view, the window's region leaves a hole (`reveal`).

use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};
use std::sync::{Arc, OnceLock};

use cordis_render::RenderError;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, DeleteObject, RGN_DIFF, SetWindowRgn,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HTTRANSPARENT, RegisterClassW, SW_HIDE,
    SW_SHOWNA, SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOZORDER, SetWindowPos, ShowWindow,
    WM_NCHITTEST, WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS, WS_DISABLED, WS_EX_NOREDIRECTIONBITMAP,
};

use super::clip_hole;
use crate::RenderSurface;
use crate::model::grid::Area;

/// One terminal's drawing surface inside a GPUI window: made on GPUI's
/// thread for that window, and handed to `TerminalView::new`, which places
/// it at the view's bounds from then on.
pub struct ChildSurface {
    hwnd: HWND,
    placement: Cell<Option<Placement>>,
    /// The holes the window's region leaves now, in its own pixels.
    holes: RefCell<Vec<Rect>>,
}

#[derive(Clone, Copy, PartialEq)]
struct Placement {
    bounds: Rect,
    scale: f32,
    hidden: bool,
}

/// Device pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Rect {
    /// `area`'s points in pixels, each edge and size rounded as the view
    /// rounds its surface's size, so the window and its swapchain agree.
    fn of(area: Area, scale: f32) -> Self {
        let pixels = |points: f32| (points * scale).round() as i32;
        Self {
            x: pixels(area.x),
            y: pixels(area.y),
            width: pixels(area.width),
            height: pixels(area.height),
        }
    }

    fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }
}

impl ChildSurface {
    /// A surface in `window`, hidden until a view places it. On GPUI's
    /// thread, which owns the window. An error is a window this platform
    /// cannot draw a terminal into.
    pub fn attach(window: &gpui::Window) -> Result<Self, String> {
        let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return Err("not a Win32 window".to_owned());
        };
        let hwnd = create_child(win32.hwnd.get() as HWND)?;
        Ok(Self { hwnd, placement: Cell::new(None), holes: RefCell::new(Vec::new()) })
    }

    /// A surface over the window, not yet initialized. The window stays
    /// until this value drops, after the surface is closed.
    pub(crate) fn render_surface(&self) -> Result<Arc<RenderSurface>, RenderError> {
        RenderSurface::from_hwnd(self.hwnd as u64)
    }

    pub(crate) fn prepare_draw(&self) {}

    /// The window is drawn opaque: glass does not show through it.
    pub(crate) fn set_translucent(&self, _translucent: bool) {}

    /// Whether the window is on screen.
    pub(crate) fn shown(&self) -> bool {
        self.placement.get().is_some_and(|placement| !placement.hidden)
    }

    /// `rect` is in points from the top left of GPUI's client area.
    pub(crate) fn place(&self, rect: Area, scale: f32, visible: bool) {
        let bounds = Rect::of(rect, scale);
        let next = Placement { bounds, scale, hidden: !visible || bounds.is_empty() };
        let previous = self.placement.get();
        if previous == Some(next) {
            return;
        }
        // SAFETY: the window is this value's own, used on the thread that made it.
        unsafe {
            if previous.is_none_or(|old| old.bounds != next.bounds) {
                SetWindowPos(
                    self.hwnd,
                    null_mut(),
                    bounds.x,
                    bounds.y,
                    bounds.width.max(1),
                    bounds.height.max(1),
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
                );
            }
            if previous.is_none_or(|old| old.hidden != next.hidden) {
                ShowWindow(self.hwnd, if next.hidden { SW_HIDE } else { SW_SHOWNA });
            }
        }
        self.placement.set(Some(next));
    }

    /// `holes` are in the same top-left points as [`Self::place`], and do
    /// not overlap. None lets the window cover its whole frame again.
    pub(crate) fn reveal(&self, terminal: Area, holes: &[Area]) {
        let scale = self.placement.get().map_or(1.0, |placement| placement.scale);
        let local: Vec<Rect> = holes
            .iter()
            .filter_map(|hole| clip_hole(terminal, *hole))
            .map(|hole| Rect::of(hole, scale))
            .filter(|hole| !hole.is_empty())
            .collect();
        if *self.holes.borrow() == local {
            return;
        }
        let size = Rect::of(Area { x: 0.0, y: 0.0, ..terminal }, scale);
        // SAFETY: the window is this value's own; each region made here is
        // deleted here, except the one the window takes on success.
        unsafe {
            if local.is_empty() {
                SetWindowRgn(self.hwnd, null_mut(), 1);
            } else {
                let region = CreateRectRgn(0, 0, size.width, size.height);
                for hole in &local {
                    let cut =
                        CreateRectRgn(hole.x, hole.y, hole.x + hole.width, hole.y + hole.height);
                    CombineRgn(region, region, cut, RGN_DIFF);
                    DeleteObject(cut);
                }
                if SetWindowRgn(self.hwnd, region, 1) == 0 {
                    DeleteObject(region);
                }
            }
        }
        self.holes.replace(local);
    }

    /// The input method's composing text. Not drawn here yet: the child
    /// window covers GPUI's drawing, and the input method's own candidate
    /// window is all that shows.
    pub(crate) fn preedit(&self, _marked: &str, _caret: Area, _row: f32, _scale: f32) {}

    /// Off screen, keeping its size; uncovered for when it comes back.
    pub(crate) fn hide(&self) {
        if let Some(mut placement) = self.placement.get() {
            if placement.hidden {
                return;
            }
            placement.hidden = true;
            self.placement.set(Some(placement));
        }
        // SAFETY: the window is this value's own.
        unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        self.reveal(Area::default(), &[]);
    }
}

impl Drop for ChildSurface {
    fn drop(&mut self) {
        // SAFETY: the window is this value's own, and the view closed the
        // surface drawing into it before letting go of this value.
        unsafe { DestroyWindow(self.hwnd) };
    }
}

/// Input passes through to the window underneath, GPUI's.
unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCHITTEST {
        return HTTRANSPARENT as LRESULT;
    }
    // SAFETY: the arguments are the system's own, passed on unchanged.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// A hidden child of `parent`, with no bitmap of its own to draw into:
/// DirectComposition presents straight into it.
fn create_child(parent: HWND) -> Result<HWND, String> {
    static CLASS: OnceLock<Vec<u16>> = OnceLock::new();
    let name = CLASS.get_or_init(|| {
        let name: Vec<u16> = "CordisTerminalSurface\0".encode_utf16().collect();
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            // SAFETY: null asks for this process's own module.
            hInstance: unsafe { GetModuleHandleW(null()) },
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        // A failure shows as the window failing below, with its reason.
        // SAFETY: the class and its name outlive the process's windows.
        unsafe { RegisterClassW(&class) };
        name
    });
    // SAFETY: `parent` is GPUI's live window, on the thread that owns it.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            name.as_ptr(),
            null(),
            WS_CHILD | WS_CLIPSIBLINGS | WS_DISABLED,
            0,
            0,
            1,
            1,
            parent,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    };
    if hwnd.is_null() {
        Err(format!("terminal window: {}", std::io::Error::last_os_error()))
    } else {
        Ok(hwnd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_round_to_the_pixels_the_view_sizes_its_surface_by() {
        let area = Area { x: 10.3, y: 20.0, width: 100.5, height: 80.0 };
        assert_eq!(Rect::of(area, 1.5), Rect { x: 15, y: 30, width: 151, height: 120 });
        assert!(Rect::of(Area { width: 0.2, ..area }, 1.0).is_empty());
    }
}
