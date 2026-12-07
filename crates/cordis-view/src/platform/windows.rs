//! The terminal's child surface on Windows.
//!
//! The surface is a child window of GPUI's, with a DirectComposition swapchain.
//! A window would take the pointer and the keys from
//! GPUI; this one is disabled and answers every hit test as transparent, so
//! input reaches GPUI as it does over a Mac's layer, and the view handles it
//! there. The swapchain blends over the window backdrop. Where the host draws
//! over the terminal, the child window's region leaves a hole (`reveal`).

use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};
use std::sync::{Arc, OnceLock};

use cordis_render::RenderError;
use gpui::{Bounds, DevicePixels, Pixels, point, size};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, HRGN, RGN_DIFF, RGN_ERROR,
    SetWindowRgn,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HTTRANSPARENT, IsIconic, IsWindowVisible,
    RegisterClassW, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOZORDER, SetWindowPos,
    ShowWindow, WM_NCHITTEST, WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS, WS_DISABLED,
    WS_EX_NOREDIRECTIONBITMAP,
};

use crate::model::grid::Area;
use crate::{RenderSurface, SurfaceOverlay};

/// One terminal's drawing surface inside a GPUI window: made on GPUI's
/// thread for that window, and handed to `TerminalView::new`, which places
/// it at the view's bounds from then on.
pub struct ChildSurface {
    hwnd: HWND,
    parent: HWND,
    placement: Cell<Option<Placement>>,
    /// The window's extent and cutouts, in its own pixels.
    clip: RefCell<SurfaceClip>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cutout {
    bounds: Rect,
    diameter: i32,
}

/// A Win32 child surface's visible region after subtracting the host's overlays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceClip(Option<(Rect, Vec<Cutout>)>);

impl SurfaceClip {
    /// Convert painted overlays to the exact device pixels of the native child.
    pub fn from_logical_overlays(
        bounds: Bounds<DevicePixels>,
        scale: f32,
        overlays: impl IntoIterator<Item = SurfaceOverlay>,
    ) -> Self {
        Self::from_overlays(
            bounds,
            overlays.into_iter().map(|overlay| {
                let diameter = (2.0 * f32::from(overlay.radius) * scale).round() as i32;
                (snap_device_bounds(overlay.bounds, scale), diameter)
            }),
        )
    }

    /// Bounds and overlays are in parent device pixels. Each overlay also
    /// gives its corner diameter in device pixels, or zero for a rectangle.
    pub fn from_overlays(
        bounds: Bounds<DevicePixels>,
        overlays: impl IntoIterator<Item = (Bounds<DevicePixels>, i32)>,
    ) -> Self {
        let surface = Rect::from(bounds);
        if surface.is_empty() {
            return Self::default();
        }
        let local: Vec<_> = overlays
            .into_iter()
            .filter_map(|(bounds, diameter)| localize(surface, bounds.into(), diameter))
            .collect();
        let size = Rect { x: 0, y: 0, ..surface };
        Self((!local.is_empty()).then_some((size, local)))
    }

    pub fn is_unclipped(&self) -> bool {
        self.0.is_none()
    }

    /// Sets the region, transferring its handle to Windows on success.
    ///
    /// # Safety
    /// `hwnd` must be a live Win32 child window owned by the current thread.
    pub unsafe fn apply(&self, hwnd: isize) -> bool {
        let region = match &self.0 {
            Some((size, holes)) => match cutout_region(*size, holes) {
                Some(region) => region,
                None => return false,
            },
            None => null_mut(),
        };
        // SAFETY: the caller owns this live window. The region was created above.
        unsafe {
            if SetWindowRgn(hwnd as HWND, region, 1) != 0 {
                true
            } else {
                if !region.is_null() {
                    DeleteObject(region);
                }
                false
            }
        }
    }
}

impl From<Bounds<DevicePixels>> for Rect {
    fn from(bounds: Bounds<DevicePixels>) -> Self {
        Self {
            x: bounds.origin.x.0,
            y: bounds.origin.y.0,
            width: bounds.size.width.0,
            height: bounds.size.height.0,
        }
    }
}

/// Snap both edges of each axis to the same device pixels GPUI paints.
pub fn snap_device_bounds(bounds: Bounds<Pixels>, scale: f32) -> Bounds<DevicePixels> {
    Rect::of(bounds.into(), scale).device_bounds()
}

impl Rect {
    /// Round the edges in the parent's coordinate space. Adjacent areas
    /// get the same boundary even at a fractional monitor scale.
    fn of(area: Area, scale: f32) -> Self {
        // GPUI's painted bounds round half-pixel ties toward zero.
        let pixels = |points: f32| {
            let scaled = points * scale;
            (scaled.abs() - 0.5).ceil().copysign(scaled) as i32
        };
        let x = pixels(area.x);
        let y = pixels(area.y);
        Self {
            x,
            y,
            width: (pixels(area.x + area.width) - x).max(0),
            height: (pixels(area.y + area.height) - y).max(0),
        }
    }

    fn device_bounds(self) -> Bounds<DevicePixels> {
        Bounds::new(
            point(DevicePixels(self.x), DevicePixels(self.y)),
            size(DevicePixels(self.width), DevicePixels(self.height)),
        )
    }

    fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    fn intersects(self, other: Self) -> bool {
        self.x < other.x + other.width
            && self.x + self.width > other.x
            && self.y < other.y + other.height
            && self.y + self.height > other.y
    }
}

impl ChildSurface {
    /// The grid and native window use the same physical extent and origin.
    pub(crate) fn grid_geometry(area: Area, scale: f32) -> (Area, (u32, u32)) {
        let rect = Rect::of(area, scale);
        let pixels = (rect.width.max(0) as u32, rect.height.max(0) as u32);
        let aligned = Area {
            x: rect.x as f32 / scale,
            y: rect.y as f32 / scale,
            width: pixels.0 as f32 / scale,
            height: pixels.1 as f32 / scale,
        };
        (aligned, pixels)
    }

    /// A surface in `window`, hidden until a view places it. On GPUI's
    /// thread, which owns the window. An error is a window this platform
    /// cannot draw a terminal into.
    pub fn attach(window: &gpui::Window) -> Result<Self, String> {
        let handle = HasWindowHandle::window_handle(window).map_err(|error| error.to_string())?;
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return Err("not a Win32 window".to_owned());
        };
        let parent = win32.hwnd.get() as HWND;
        let hwnd = create_child(parent)?;
        super::windows_wheel::attach(parent);
        Ok(Self { hwnd, parent, placement: Cell::new(None), clip: RefCell::default() })
    }

    /// A surface over the window, not yet initialized. The window stays
    /// until this value drops, after the surface is closed.
    pub(crate) fn render_surface(&self) -> Result<Arc<RenderSurface>, RenderError> {
        RenderSurface::from_hwnd(self.hwnd as u64)
    }

    pub(crate) fn prepare_draw(&self) {}

    /// DirectComposition always blends the surface's alpha.
    pub(crate) fn set_translucent(&self, _translucent: bool) {}

    /// Whether the window is on screen.
    pub(crate) fn shown(&self) -> bool {
        self.placement.get().is_some_and(|placement| !placement.hidden) && self.parent_visible()
    }

    pub(crate) fn parent_visible(&self) -> bool {
        // SAFETY: these are read-only queries on the window that owns this child.
        // Native state changes before GPUI delivers its visibility notification.
        unsafe { IsWindowVisible(self.parent) != 0 && IsIconic(self.parent) == 0 }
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

    /// `holes` are in the same top-left points as [`Self::place`]. Overlap
    /// is allowed. An empty list restores the whole surface.
    pub(crate) fn reveal(&self, terminal: Area, holes: &[SurfaceOverlay]) {
        let scale = self.placement.get().map_or(1.0, |placement| placement.scale);
        let surface = Rect::of(terminal, scale).device_bounds();
        let next = SurfaceClip::from_logical_overlays(surface, scale, holes.iter().copied());
        if *self.clip.borrow() == next {
            return;
        }
        // SAFETY: this is the live child owned by this view and this thread.
        if unsafe { next.apply(self.hwnd as isize) } {
            self.clip.replace(next);
        }
    }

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

fn localize(surface: Rect, rect: Rect, diameter: i32) -> Option<Cutout> {
    (!rect.is_empty() && rect.intersects(surface)).then(|| Cutout {
        bounds: Rect { x: rect.x - surface.x, y: rect.y - surface.y, ..rect },
        diameter: diameter.clamp(0, rect.width.min(rect.height)),
    })
}

fn cutout_region(size: Rect, holes: &[Cutout]) -> Option<HRGN> {
    // SAFETY: all region handles are created here. On success the caller owns
    // the combined region. Every temporary region is deleted here.
    unsafe {
        let region = CreateRectRgn(0, 0, size.width, size.height);
        if region.is_null() {
            return None;
        }
        for &Cutout { bounds, diameter } in holes {
            let right = bounds.x + bounds.width;
            let bottom = bounds.y + bounds.height;
            let cut = if diameter > 0 {
                // GDI's rounded region needs one more device pixel on these edges.
                CreateRoundRectRgn(bounds.x, bounds.y, right + 1, bottom + 1, diameter, diameter)
            } else {
                CreateRectRgn(bounds.x, bounds.y, right, bottom)
            };
            let subtracted = if cut.is_null() {
                false
            } else {
                let result = CombineRgn(region, region, cut, RGN_DIFF);
                DeleteObject(cut);
                result != RGN_ERROR
            };
            if !subtracted {
                DeleteObject(region);
                return None;
            }
        }
        Some(region)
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

/// A hidden child of `parent`. DirectComposition supplies its pixels.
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
        assert!(Rect::of(Area { x: 10.0, width: 0.25, ..area }, 1.0).is_empty());
        assert_eq!(Rect::of(Area { x: 10.375, width: 0.25, ..area }, 1.0).width, 1);
    }

    #[test]
    fn adjacent_panes_share_rounded_edges_at_fractional_scales() {
        let area = Area { x: 10.75, y: 20.25, width: 100.375, height: 80.25 };
        assert_eq!(Rect::of(area, 1.25), Rect { x: 13, y: 25, width: 126, height: 101 });
        for scale in [1.25, 1.5, 1.75, 2.0] {
            let left = Rect::of(area, scale);
            let right = Rect::of(Area { x: area.x + area.width, ..area }, scale);
            let below = Rect::of(Area { y: area.y + area.height, ..area }, scale);
            assert_eq!(left.x + left.width, right.x);
            assert_eq!(left.y + left.height, below.y);

            let (aligned, pixels) = ChildSurface::grid_geometry(area, scale);
            assert_eq!(Rect::of(aligned, scale), left);
            assert_eq!(pixels, (left.width as u32, left.height as u32));
        }
    }

    #[tokio::test]
    #[ignore = "requires a Windows desktop session and a DX12 adapter"]
    async fn a_native_terminal_draws_and_resizes() {
        use cordis_render::{Frame, Overlay, Palette, SurfaceSize};
        use windows_sys::Win32::Foundation::{POINT, RECT};
        use windows_sys::Win32::Graphics::Gdi::{
            ClientToScreen, CreateSolidBrush, GetDC, GetPixel, ReleaseDC, UpdateWindow,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetClientRect, SW_SHOWMINNOACTIVE, UnregisterClassW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
        };

        let name: Vec<_> = "CordisCompositionTest\0".encode_utf16().collect();
        let backdrop = 0x7B_D5_28;
        // SAFETY: this test creates and owns both windows on the current thread.
        let module = unsafe { GetModuleHandleW(null()) };
        let brush = unsafe { CreateSolidBrush(backdrop) };
        let class = WNDCLASSW {
            lpfnWndProc: Some(DefWindowProcW),
            hInstance: module,
            hbrBackground: brush,
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        assert_ne!(unsafe { RegisterClassW(&class) }, 0);
        let parent = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST,
                name.as_ptr(),
                null(),
                WS_OVERLAPPEDWINDOW,
                40,
                60,
                420,
                300,
                null_mut(),
                null_mut(),
                module,
                null(),
            )
        };
        assert!(!parent.is_null());
        unsafe {
            ShowWindow(parent, SW_SHOWNA);
            UpdateWindow(parent);
        }
        let expect_pixel = |x, y, expected| {
            let mut sample = POINT { x, y };
            assert_ne!(unsafe { ClientToScreen(parent, &mut sample) }, 0);
            let mut last = 0;
            for _ in 0..40 {
                let dc = unsafe { GetDC(null_mut()) };
                assert!(!dc.is_null());
                last = unsafe { GetPixel(dc, sample.x, sample.y) };
                unsafe { ReleaseDC(null_mut(), dc) };
                if last == expected {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            assert_eq!(last, expected, "composited desktop pixel at {x}, {y}");
        };
        expect_pixel(120, 80, backdrop);
        let layer = ChildSurface {
            hwnd: create_child(parent).unwrap(),
            parent,
            placement: Cell::new(None),
            clip: RefCell::default(),
        };
        let size = SurfaceSize { width: 160, height: 100 };
        let area = Area { x: 0.0, y: 0.0, width: 160.0, height: 100.0 };
        layer.place(area, 1.0, true);
        let attachment =
            unsafe { cordis_render::NativeAttachment::hwnd(layer.hwnd as isize) }.unwrap();
        let mut renderer = attachment.initialize(size).await.unwrap();
        let mut frame = Frame::blank(16, 5);
        frame.lines[0].runs[0].text = "Cordis test     ".into();
        let mut palette = Palette::dark();
        palette.background = cordis_render::Rgba { red: 0.0, green: 0.0, blue: 1.0, alpha: 1.0 };
        let draw = |renderer: &mut cordis_render::TerminalRenderer, palette: &Palette| {
            renderer.draw_frame(&frame, palette, &Overlay::default(), 14.0).unwrap()
        };
        assert!(draw(&mut renderer, &palette), "the first frame was presented");
        expect_pixel(120, 80, 0xFF_00_00);
        let overlay = |x, y, width, height, radius| SurfaceOverlay {
            bounds: gpui::Bounds::new(
                gpui::point(gpui::px(x), gpui::px(y)),
                gpui::size(gpui::px(width), gpui::px(height)),
            ),
            radius: gpui::px(radius),
        };
        let covers = [
            overlay(110.0, 70.0, 20.0, 20.0, 0.0),
            overlay(115.0, 75.0, 20.0, 10.0, 0.0),
            overlay(60.0, 70.0, 20.0, 20.0, 0.0),
        ];
        layer.reveal(area, &covers);
        expect_pixel(120, 80, backdrop);
        expect_pixel(70, 80, backdrop);
        expect_pixel(100, 80, 0xFF_00_00);

        let cards =
            [overlay(110.0, 35.0, 40.0, 20.0, 10.0), overlay(110.0, 60.0, 40.0, 20.0, 10.0)];
        layer.reveal(area, &cards);
        expect_pixel(130, 45, backdrop);
        expect_pixel(130, 54, backdrop);
        expect_pixel(130, 55, 0xFF_00_00);
        expect_pixel(130, 57, 0xFF_00_00);
        expect_pixel(130, 70, backdrop);
        expect_pixel(110, 35, 0xFF_00_00);
        expect_pixel(149, 35, 0xFF_00_00);
        expect_pixel(149, 45, backdrop);
        expect_pixel(150, 45, 0xFF_00_00);

        let wider = Area { width: 240.0, ..area };
        layer.place(wider, 1.0, true);
        renderer.resize(SurfaceSize { width: 240, height: 100 });
        layer.reveal(wider, &covers);
        assert!(draw(&mut renderer, &palette), "the wider frame was presented");
        expect_pixel(200, 80, 0xFF_00_00);
        expect_pixel(120, 80, backdrop);
        expect_pixel(70, 80, backdrop);

        layer.reveal(wider, &[]);
        expect_pixel(120, 80, 0xFF_00_00);
        expect_pixel(70, 80, 0xFF_00_00);
        palette.background.alpha = 0.0;
        renderer.resize(SurfaceSize { width: 240, height: 100 });
        assert!(draw(&mut renderer, &palette), "the same size keeps the surface usable");
        expect_pixel(120, 80, backdrop);
        renderer.set_veil(0.4);
        assert!(draw(&mut renderer, &palette), "the disconnected frame was presented");
        expect_pixel(120, 80, backdrop);
        renderer.set_veil(0.0);
        let next = Area { height: 160.0, ..wider };
        layer.place(next, 1.0, true);
        renderer.resize(SurfaceSize { width: 240, height: 160 });
        assert!(draw(&mut renderer, &palette), "the resized frame was presented");
        layer.hide();
        layer.place(next, 1.0, true);
        assert!(draw(&mut renderer, &palette), "the surface presents after being shown again");

        let area = Area { x: 10.75, y: 20.25, width: 100.375, height: 80.25 };
        let (aligned, (width, height)) = ChildSurface::grid_geometry(area, 1.25);
        layer.place(aligned, 1.25, true);
        let mut client = RECT::default();
        // SAFETY: the test owns this window and the rectangle is writable.
        assert_ne!(unsafe { GetClientRect(layer.hwnd, &mut client) }, 0);
        assert_eq!((client.right as u32, client.bottom as u32), (width, height));
        renderer.resize(SurfaceSize { width, height });
        palette.background.alpha = 1.0;
        assert!(draw(&mut renderer, &palette), "the fractionally scaled frame was presented");
        expect_pixel(138, 100, 0xFF_00_00);
        expect_pixel(139, 100, backdrop);
        expect_pixel(100, 125, 0xFF_00_00);
        expect_pixel(100, 126, backdrop);
        // The pane begins partway through this card's left radius.
        layer.reveal(aligned, &[overlay(area.x - 8.0, area.y + 12.0, 40.0, 28.0, 10.0)]);
        expect_pixel(13, 43, backdrop);
        expect_pixel(35, 38, 0xFF_00_00);
        layer.reveal(aligned, &[overlay(area.x, area.y, area.width, area.height, 0.0)]);
        expect_pixel(138, 100, backdrop);

        let blank = Frame { cursor_visible: false, ..Frame::blank(16, 5) };
        for (scale, area, origin, cutout) in [
            (
                1.25,
                Area { x: 10.0, y: 18.0, width: 100.0, height: 72.0 },
                (12, 22),
                (25, 37, 55, 57),
            ),
            (
                1.5,
                Area { x: 11.0, y: 15.0, width: 100.0, height: 72.0 },
                (16, 22),
                (30, 45, 66, 69),
            ),
        ] {
            let (aligned, (width, height)) = ChildSurface::grid_geometry(area, scale);
            layer.place(aligned, scale, true);
            renderer.resize(SurfaceSize { width, height });
            layer.reveal(aligned, &[overlay(20.0, 30.0, 24.0, 16.0, 0.0)]);
            assert!(
                renderer.draw_frame(&blank, &palette, &Overlay::default(), 14.0).unwrap(),
                "the rescaled frame was presented"
            );
            let (x, y) = origin;
            expect_pixel(x, y, 0xFF_00_00);
            expect_pixel(x - 1, y, backdrop);
            expect_pixel(x, y - 1, backdrop);
            let (left, top, right, bottom) = cutout;
            let (center_x, center_y) = ((left + right) / 2, (top + bottom) / 2);
            expect_pixel(left, center_y, backdrop);
            expect_pixel(center_x, top, backdrop);
            expect_pixel(right - 1, center_y, backdrop);
            expect_pixel(center_x, bottom - 1, backdrop);
            expect_pixel(left - 1, center_y, 0xFF_00_00);
            expect_pixel(center_x, top - 1, 0xFF_00_00);
            expect_pixel(right, center_y, 0xFF_00_00);
            expect_pixel(center_x, bottom, 0xFF_00_00);
        }

        assert!(layer.shown());
        unsafe { ShowWindow(parent, SW_HIDE) };
        assert!(!layer.shown());
        unsafe { ShowWindow(parent, SW_SHOWNA) };
        assert!(layer.shown());
        unsafe { ShowWindow(parent, SW_SHOWMINNOACTIVE) };
        assert_ne!(unsafe { IsIconic(parent) }, 0);
        assert!(!layer.shown());

        drop(renderer);
        drop(layer);
        unsafe {
            DestroyWindow(parent);
            UnregisterClassW(name.as_ptr(), module);
            DeleteObject(brush);
        }
    }
}
