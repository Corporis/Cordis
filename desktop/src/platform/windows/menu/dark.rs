//! Dark menu rows with Win32 tracking, sizing, and accessible names.

use std::collections::HashMap;
use std::mem::size_of;

use cordis_desktop_core::tab_menu::Entry;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, CreateFontIndirectW, CreateSolidBrush, DT_END_ELLIPSIS,
    DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, FillRect, GetDC,
    GetSysColor, GetTextExtentPoint32W, GetTextMetricsW, HBRUSH, HDC, HFONT,
    MONITOR_DEFAULTTONEAREST, MonitorFromPoint, ReleaseDC, RestoreDC, SaveDC, SelectObject,
    SetBkMode, SetTextColor, TEXTMETRICW, TRANSPARENT,
};
use windows_sys::Win32::UI::Accessibility::{MSAA_MENU_SIG, MSAAMENUINFO};
use windows_sys::Win32::UI::Controls::{
    DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_CHECKED, ODS_DISABLED, ODS_GRAYED, ODS_SELECTED,
    ODT_MENU,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI, SystemParametersInfoForDpi,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::super::placement::monitor_work_area;
use super::super::theme::{DARK_SURFACE, DARK_TEXT, brush};
use super::{Menu, MenuAnchor, wide};

struct Row {
    accessibility: MSAAMENUINFO,
    name: Vec<u16>,
    shortcut: Vec<u16>,
    first: Option<char>,
    separator: bool,
}

struct Paint {
    dpi: u32,
    max_width: i32,
    font: HFONT,
    background: HBRUSH,
    rows: HashMap<usize, Box<Row>>,
}

impl Drop for Paint {
    fn drop(&mut self) {
        // SAFETY: the popup has stopped tracking and the menu has been destroyed.
        unsafe {
            DeleteObject(self.font);
            DeleteObject(self.background);
        }
    }
}

pub(super) fn track(anchor: &MenuAnchor, menu: Menu, entries: &[Entry]) -> Option<i32> {
    let owner = anchor.owner;
    let mut paint = Paint::new(owner, anchor.screen)?;
    // Drop the menu before the font, brush, and item data that it references.
    let menu = menu;
    paint.decorate(&menu, entries)?;
    let id = (&raw const paint) as usize;
    // SAFETY: tracking and callbacks run on the owning thread before paint is dropped.
    unsafe {
        if SetWindowSubclass(owner, Some(menu_proc), id, id) == 0 {
            return None;
        }
        let chosen = anchor.track_popup(&menu, 0);
        RemoveWindowSubclass(owner, Some(menu_proc), id);
        Some(chosen)
    }
}

impl Paint {
    fn new(owner: HWND, point: POINT) -> Option<Self> {
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        // SAFETY: the metrics buffer is writable, and all objects are created for this popup.
        unsafe {
            let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
            let (mut dpi, mut vertical) = (0, 0);
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut vertical) < 0 || dpi == 0
            {
                dpi = GetDpiForWindow(owner).max(USER_DEFAULT_SCREEN_DPI);
            }
            let max_width =
                monitor_work_area(monitor).map_or(i32::MAX, |work| work.right - work.left);
            if SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS,
                metrics.cbSize,
                (&raw mut metrics).cast(),
                0,
                dpi,
            ) == 0
            {
                return None;
            }
            let font = CreateFontIndirectW(&metrics.lfMenuFont);
            let background = CreateSolidBrush(DARK_SURFACE);
            let paint = Self { dpi, max_width, font, background, rows: HashMap::new() };
            (!font.is_null() && !background.is_null()).then_some(paint)
        }
    }

    fn px(&self, points: i32) -> i32 {
        (points * self.dpi as i32 + 48) / USER_DEFAULT_SCREEN_DPI as i32
    }

    fn decorate(&mut self, menu: &Menu, entries: &[Entry]) -> Option<()> {
        let info = MENUINFO {
            cbSize: size_of::<MENUINFO>() as u32,
            fMask: MIM_BACKGROUND | MIM_STYLE | MIM_APPLYTOSUBMENUS,
            hbrBack: self.background,
            dwStyle: MNS_NOCHECK,
            ..Default::default()
        };
        // SAFETY: windows keeps the background brush until the menu is destroyed.
        if unsafe { SetMenuInfo(menu.0, &info) } == 0 {
            return None;
        }
        self.decorate_rows(menu.0, entries)
    }

    fn decorate_rows(&mut self, menu: HMENU, entries: &[Entry]) -> Option<()> {
        for (index, entry) in entries.iter().enumerate() {
            let (title, separator) = match entry {
                Entry::Item { title, .. } => (title.as_str(), false),
                Entry::Submenu { title, entries } => {
                    // SAFETY: this menu owns the submenu, and no tracking has started yet.
                    let submenu = unsafe { GetSubMenu(menu, index as i32) };
                    self.decorate_rows(submenu, entries)?;
                    (title.as_str(), false)
                }
                Entry::Separator => ("", true),
            };
            let (label, shortcut) = title.split_once('\t').unwrap_or((title, ""));
            let mut row = Box::new(Row {
                accessibility: MSAAMENUINFO::default(),
                name: wide(label),
                shortcut: wide(shortcut),
                first: label.trim_start().chars().next(),
                separator,
            });
            row.accessibility = MSAAMENUINFO {
                dwMSAASignature: MSAA_MENU_SIG as u32,
                cchWText: (row.name.len() - 1) as u32,
                pszWText: row.name.as_mut_ptr(),
            };
            let data = (&raw mut row.accessibility) as usize;
            self.rows.insert(data, row);
            let item = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_DATA,
                fType: MFT_OWNERDRAW | if separator { MFT_SEPARATOR } else { 0 },
                dwItemData: data,
                ..Default::default()
            };
            // SAFETY: the item remains boxed until tracking stops and the menu is destroyed.
            if unsafe { SetMenuItemInfoW(menu, index as u32, 1, &item) } == 0 {
                return None;
            }
        }
        Some(())
    }

    fn measure(&self, owner: HWND, item: &mut MEASUREITEMSTRUCT, row: &Row) {
        if row.separator {
            item.itemWidth = 0;
            item.itemHeight = self.px(9) as u32;
            return;
        }
        let mut metrics = TEXTMETRICW::default();
        let mut shortcut = SIZE::default();
        let mut label = SIZE::default();
        // SAFETY: the buffers are local and the menu font outlives the measurement.
        unsafe {
            let context = GetDC(owner);
            if !context.is_null() {
                let old = SelectObject(context, self.font);
                GetTextMetricsW(context, &mut metrics);
                text_extent(context, &row.name, &mut label);
                text_extent(context, &row.shortcut, &mut shortcut);
                SelectObject(context, old);
                ReleaseDC(owner, context);
            }
        }
        let spacing = self.px(if shortcut.cx > 0 { 68 } else { 44 });
        let width = (label.cx + shortcut.cx + spacing).max(self.px(150));
        item.itemWidth = width.min((self.max_width - self.px(12)).max(1)) as u32;
        item.itemHeight = (metrics.tmHeight + self.px(8)).max(self.px(25)) as u32;
    }

    fn draw(&self, item: &DRAWITEMSTRUCT, row: &Row) {
        let context = item.hDC;
        let bounds = item.rcItem;
        let disabled = item.itemState & (ODS_DISABLED | ODS_GRAYED) != 0;
        let selected = item.itemState & ODS_SELECTED != 0 && !disabled && !row.separator;
        // SAFETY: Win32 supplies a drawing context valid until the paint message returns.
        unsafe {
            let saved = SaveDC(context);
            if saved == 0 {
                return;
            }
            let surface = if selected { GetSysColor(COLOR_HIGHLIGHT) } else { DARK_SURFACE };
            FillRect(context, &bounds, brush(context, surface));
            if row.separator {
                let middle = bounds.top + (bounds.bottom - bounds.top) / 2;
                let line = RECT {
                    left: bounds.left + self.px(8),
                    right: bounds.right - self.px(8),
                    top: middle,
                    bottom: middle + self.px(1),
                };
                FillRect(context, &line, brush(context, 0x555555));
            } else {
                SelectObject(context, self.font);
                SetBkMode(context, TRANSPARENT as i32);
                let text = if selected {
                    GetSysColor(COLOR_HIGHLIGHTTEXT)
                } else if disabled {
                    0xa0a0a0
                } else {
                    DARK_TEXT
                };
                SetTextColor(context, text);
                let mut label = RECT {
                    left: bounds.left + self.px(25),
                    right: bounds.right - self.px(19),
                    ..bounds
                };
                if item.itemState & ODS_CHECKED != 0 {
                    let mut mark =
                        RECT { left: bounds.left + self.px(7), right: label.left, ..bounds };
                    draw_text(context, &[0x2713, 0], &mut mark, 0);
                }
                if row.shortcut.len() > 1 {
                    let mut extent = SIZE::default();
                    text_extent(context, &row.shortcut, &mut extent);
                    let mut shortcut =
                        RECT { left: (label.right - extent.cx).max(label.left), ..label };
                    label.right = (shortcut.left - self.px(16)).max(label.left);
                    if !selected && !disabled {
                        SetTextColor(context, 0xbfbfbf);
                    }
                    draw_text(context, &row.shortcut, &mut shortcut, DT_RIGHT);
                    SetTextColor(context, text);
                }
                draw_text(context, &row.name, &mut label, 0);
            }
            RestoreDC(context, saved);
        }
    }

    fn menu_char(&self, menu: HMENU, key: u16) -> Option<LRESULT> {
        let key = char::from_u32(u32::from(key))?.to_lowercase().next()?;
        let mut matches = Vec::new();
        let mut selected = None;
        // SAFETY: Win32 provides the current popup handle with WM_MENUCHAR.
        unsafe {
            for index in 0..GetMenuItemCount(menu).max(0) as u32 {
                let mut item = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_DATA | MIIM_STATE,
                    ..Default::default()
                };
                if GetMenuItemInfoW(menu, index, 1, &mut item) == 0 {
                    continue;
                }
                if item.fState & MFS_HILITE != 0 {
                    selected = Some(index);
                }
                if item.fState & MFS_DISABLED == 0
                    && self
                        .rows
                        .get(&item.dwItemData)
                        .and_then(|row| row.first)
                        .and_then(|first| first.to_lowercase().next())
                        == Some(key)
                {
                    matches.push(index);
                }
            }
        }
        let first = *matches.first()?;
        let (index, action) = if matches.len() == 1 {
            (first, MNC_EXECUTE)
        } else {
            let next =
                selected.and_then(|selected| matches.into_iter().find(|index| *index > selected));
            (next.unwrap_or(first), MNC_SELECT)
        };
        Some((index | action << 16) as LRESULT)
    }
}

fn text_extent(context: HDC, text: &[u16], size: &mut SIZE) {
    // SAFETY: the menu stores terminated UTF-16 and the output buffer is writable.
    unsafe { GetTextExtentPoint32W(context, text.as_ptr(), (text.len() - 1) as i32, size) };
}

fn draw_text(context: HDC, text: &[u16], bounds: &mut RECT, flags: u32) {
    if bounds.right > bounds.left {
        // SAFETY: the menu stores terminated UTF-16 and supplies its row bounds.
        unsafe {
            DrawTextW(
                context,
                text.as_ptr(),
                -1,
                bounds,
                DT_NOPREFIX | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | flags,
            );
        }
    }
}

unsafe extern "system" fn menu_proc(
    owner: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: the callback borrows the popup's paint data until tracking returns.
    unsafe {
        let paint = &*(data as *const Paint);
        match message {
            WM_MEASUREITEM if wparam == 0 => {
                if let Some(item) = (lparam as *mut MEASUREITEMSTRUCT).as_mut()
                    && item.CtlType == ODT_MENU
                    && let Some(row) = paint.rows.get(&item.itemData)
                {
                    paint.measure(owner, item, row);
                    return 1;
                }
            }
            WM_DRAWITEM if wparam == 0 => {
                if let Some(item) = (lparam as *const DRAWITEMSTRUCT).as_ref()
                    && item.CtlType == ODT_MENU
                    && let Some(row) = paint.rows.get(&item.itemData)
                {
                    paint.draw(item, row);
                    return 1;
                }
            }
            WM_MENUCHAR => {
                if let Some(choice) = paint.menu_char(lparam as HMENU, wparam as u16) {
                    return choice;
                }
            }
            _ => {}
        }
        DefSubclassProc(owner, message, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, GetPixel,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

    #[test]
    fn windows_measures_and_positions_dark_popups_without_covering_their_button() {
        let entries = [Entry::Item {
            title: "Open Path…\tCtrl+Alt+O".into(),
            enabled: true,
            checked: false,
            choice: 9,
        }];
        // SAFETY: this test owns a window and ends the popup from its idle message.
        unsafe {
            let class = wide("STATIC");
            let owner = CreateWindowExW(
                0,
                class.as_ptr(),
                null(),
                WS_POPUP,
                80,
                80,
                10,
                10,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!owner.is_null());
            let dpi = GetDpiForWindow(owner).max(USER_DEFAULT_SCREEN_DPI);
            let monitor = MonitorFromPoint(POINT { x: 85, y: 85 }, MONITOR_DEFAULTTONEAREST);
            let work = monitor_work_area(monitor).unwrap();
            let right = work.left + (work.right - work.left) / 2;
            let top = RECT { left: right - 120, top: work.top + 1, right, bottom: work.top + 31 };
            let low = RECT { top: work.bottom - 31, bottom: work.bottom - 1, ..top };
            let above = TPM_RIGHTALIGN | TPM_BOTTOMALIGN;
            let placements = [(top, 0), (top, above), (low, TPM_RIGHTALIGN), (low, above)];
            let results = placements.map(|(control, alignment)| {
                let mut choices = Vec::new();
                let menu = super::super::build(&entries, &mut choices).unwrap();
                let anchor = MenuAnchor::at_screen_control(owner, control, alignment);
                let mut probe = (menu.0, RECT::default());
                assert_ne!(
                    SetWindowSubclass(owner, Some(probe_popup), 0, (&raw mut probe) as usize),
                    0,
                );
                assert_ne!(SetTimer(owner, 1, 1500, None), 0);
                let result = track(&anchor, menu, &entries);
                KillTimer(owner, 1);
                RemoveWindowSubclass(owner, Some(probe_popup), 0);
                (result, probe.1)
            });
            DestroyWindow(owner);
            for ((control, _), (result, row)) in placements.into_iter().zip(results) {
                assert_eq!(result, Some(0));
                let (width, height) = (row.right - row.left, row.bottom - row.top);
                assert!(width >= (150 * dpi / 96) as i32, "popup row width was {width}");
                assert!(height >= (25 * dpi / 96) as i32, "popup row height was {height}");
                if control.top == top.top {
                    assert!(
                        row.top >= control.bottom,
                        "popup top {} above button bottom {}",
                        row.top,
                        control.bottom,
                    );
                } else {
                    assert!(
                        row.bottom <= control.top,
                        "popup bottom {} below button top {}",
                        row.bottom,
                        control.top,
                    );
                }
            }
        }
    }

    unsafe extern "system" fn probe_popup(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        data: usize,
    ) -> LRESULT {
        // SAFETY: the test owns this window and its probe until tracking returns.
        unsafe {
            if message == WM_ENTERIDLE && wparam == MSGF_MENU as WPARAM {
                let (menu, bounds) = &mut *(data as *mut (HMENU, RECT));
                GetMenuItemRect(null_mut(), *menu, 0, bounds);
                EndMenu();
            } else if message == WM_TIMER {
                EndMenu();
            } else if message == WM_NCDESTROY {
                RemoveWindowSubclass(window, Some(probe_popup), id);
            }
            DefSubclassProc(window, message, wparam, lparam)
        }
    }

    #[test]
    fn a_dark_submenu_keeps_names_choices_and_first_letter_navigation() {
        let entries = [Entry::Submenu {
            title: "Terminal".into(),
            entries: vec![
                Entry::Item {
                    title: "Open Path…\tCtrl+Alt+O".into(),
                    enabled: true,
                    checked: true,
                    choice: 9,
                },
                Entry::Item {
                    title: "Open Session".into(),
                    enabled: false,
                    checked: false,
                    choice: 4,
                },
                Entry::Separator,
                Entry::Item {
                    title: "Reconnect".into(),
                    enabled: true,
                    checked: false,
                    choice: 27,
                },
            ],
        }];
        // SAFETY: the desktop handle is only used to read DPI and get a measuring DC.
        let owner = unsafe { GetDesktopWindow() };
        let mut paint = Paint::new(owner, POINT::default()).unwrap();
        let mut choices = Vec::new();
        let menu = super::super::build(&entries, &mut choices).unwrap();
        paint.decorate(&menu, &entries).unwrap();
        assert_eq!(choices, [9, 4, 27]);
        // SAFETY: the menu, item data, and drawing buffers are owned by this test.
        unsafe {
            let submenu = GetSubMenu(menu.0, 0);
            assert_eq!(paint.menu_char(submenu, b'o'.into()), Some((MNC_EXECUTE << 16) as LRESULT));
            assert_eq!(
                paint.menu_char(submenu, b'R'.into()),
                Some(((MNC_EXECUTE << 16) | 3) as LRESULT)
            );
            let mut item = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_DATA | MIIM_STATE | MIIM_ID | MIIM_FTYPE,
                ..Default::default()
            };
            assert_ne!(GetMenuItemInfoW(submenu, 0, 1, &mut item), 0);
            assert_ne!(item.fType & MFT_OWNERDRAW, 0);
            assert_eq!(item.fState & MFS_CHECKED, MFS_CHECKED);
            assert_eq!(item.wID, 1);
            let row = &paint.rows[&item.dwItemData];
            assert_eq!(row.accessibility.dwMSAASignature, MSAA_MENU_SIG as u32);
            let name = std::slice::from_raw_parts(
                row.accessibility.pszWText,
                row.accessibility.cchWText as usize,
            );
            assert_eq!(String::from_utf16_lossy(name), "Open Path…");

            let mut measure = MEASUREITEMSTRUCT::default();
            paint.measure(owner, &mut measure, row);
            assert!(measure.itemWidth > paint.px(150) as u32);
            assert!(measure.itemHeight >= paint.px(25) as u32);
            let screen = GetDC(null_mut());
            let context = CreateCompatibleDC(screen);
            let bitmap =
                CreateCompatibleBitmap(screen, measure.itemWidth as i32, measure.itemHeight as i32);
            ReleaseDC(null_mut(), screen);
            let saved = SelectObject(context, bitmap);
            let mut draw = DRAWITEMSTRUCT {
                hDC: context,
                rcItem: RECT {
                    right: measure.itemWidth as i32,
                    bottom: measure.itemHeight as i32,
                    ..Default::default()
                },
                itemState: ODS_SELECTED | ODS_CHECKED,
                ..Default::default()
            };
            paint.draw(&draw, row);
            let selected = GetPixel(context, 1, 1);
            draw.itemState = ODS_CHECKED;
            paint.draw(&draw, row);
            let unselected = GetPixel(context, 1, 1);
            draw.itemState = ODS_SELECTED | ODS_GRAYED;
            paint.draw(&draw, row);
            let disabled = GetPixel(context, 1, 1);
            SelectObject(context, saved);
            DeleteObject(bitmap);
            DeleteDC(context);
            assert_eq!(
                (selected, unselected, disabled),
                (GetSysColor(COLOR_HIGHLIGHT), DARK_SURFACE, DARK_SURFACE,)
            );
        }
    }
}
