//! A native popup menu, with the shared menu's action indices.

use std::ptr::null;

use cordis_desktop_core::tab_menu::Entry;
use cordis_ui::Rect;
use gpui::{Bounds, Pixels, Window, point, px, size};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HMENU, IsWindow, MF_CHECKED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTALIGN, TPM_RIGHTBUTTON, TPM_VERTICAL, TPM_WORKAREA, TPMPARAMS, TrackPopupMenuEx,
};

use super::{active_window, wide};

mod dark;

struct Menu(HMENU);

impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: the root owns all submenus added to it.
        unsafe { DestroyMenu(self.0) };
    }
}

pub fn menu(entries: &[Entry]) -> Option<usize> {
    track(active_window(), entries)
}

pub(super) fn track(owner: HWND, entries: &[Entry]) -> Option<usize> {
    let mut point = POINT::default();
    // SAFETY: this writes the current screen coordinates to a local point.
    if unsafe { GetCursorPos(&mut point) } == 0 {
        return None;
    }
    MenuAnchor::at_screen(owner, point).show(entries)
}

/// A point in a window's client area, ready to use after GPUI's event handler returns.
pub(crate) struct MenuAnchor {
    owner: HWND,
    screen: POINT,
    alignment: u32,
    exclude: Option<RECT>,
}

impl MenuAnchor {
    fn at_screen(owner: HWND, screen: POINT) -> Self {
        Self { owner, screen, alignment: 0, exclude: None }
    }

    pub(crate) fn new(window: &Window, x: f32, y: f32) -> Option<Self> {
        let owner = super::hwnd(window)?;
        let origin = screen_origin(owner)?;
        let point = cordis_view::snap_device_bounds(
            Bounds::new(point(px(x), px(y)), size(px(0.0), px(0.0))),
            window.scale_factor(),
        )
        .origin;
        let screen = POINT { x: origin.x + point.x.0, y: origin.y + point.y.0 };
        Some(Self::at_screen(owner, screen))
    }

    pub(crate) fn below(window: &Window, control: Bounds<Pixels>) -> Option<Self> {
        Self::at_control(window, control, TPM_RIGHTALIGN)
    }

    /// Keep a popup attached to its painted button, even if Win32 has to flip it.
    pub(crate) fn on_button(window: &Window, button: Rect, above: bool) -> Option<Self> {
        let control = Bounds::new(
            point(px(button.x), px(button.y)),
            size(px(button.width), px(button.height)),
        );
        let alignment = if above { TPM_BOTTOMALIGN | TPM_RIGHTALIGN } else { 0 };
        Self::at_control(window, control, alignment)
    }

    fn at_control(window: &Window, control: Bounds<Pixels>, alignment: u32) -> Option<Self> {
        let owner = super::hwnd(window)?;
        let origin = screen_origin(owner)?;
        let bounds = cordis_view::snap_device_bounds(control, window.scale_factor());
        let control = RECT {
            left: origin.x + bounds.left().0,
            top: origin.y + bounds.top().0,
            right: origin.x + bounds.right().0,
            bottom: origin.y + bounds.bottom().0,
        };
        Some(Self::at_screen_control(owner, control, alignment))
    }

    fn at_screen_control(owner: HWND, control: RECT, alignment: u32) -> Self {
        let x = if alignment & TPM_RIGHTALIGN != 0 { control.right } else { control.left };
        let y = if alignment & TPM_BOTTOMALIGN != 0 { control.top } else { control.bottom };
        Self {
            owner,
            screen: POINT { x, y },
            alignment: alignment | TPM_VERTICAL | TPM_WORKAREA,
            exclude: Some(control),
        }
    }

    pub(crate) fn show(self, entries: &[Entry]) -> Option<usize> {
        // SAFETY: IsWindow checks the handle without dereferencing application memory.
        if entries.is_empty() || unsafe { IsWindow(self.owner) } == 0 {
            return None;
        }
        let mut choices = Vec::new();
        let menu = build(entries, &mut choices)?;
        let preferred = cordis_desktop_core::quick::Preferences::load().terminal.scheme.forced();
        let chosen = if super::preferences::dark_controls(preferred) {
            dark::track(&self, menu, entries).or_else(|| {
                // A partial styling failure can leave owner-drawn rows, so rebuild the menu.
                choices.clear();
                build(entries, &mut choices).map(|menu| self.track_popup(&menu, TPM_NONOTIFY))
            })?
        } else {
            self.track_popup(&menu, TPM_NONOTIFY)
        };
        usize::try_from(chosen).ok()?.checked_sub(1).and_then(|index| choices.get(index).copied())
    }

    fn track_popup(&self, menu: &Menu, flags: u32) -> i32 {
        let parameters = self.exclude.map(|rc_exclude| TPMPARAMS {
            cbSize: std::mem::size_of::<TPMPARAMS>() as u32,
            rcExclude: rc_exclude,
        });
        // SAFETY: the owner and menu belong to this thread and outlive the tracking loop.
        unsafe {
            TrackPopupMenuEx(
                menu.0,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | self.alignment | flags,
                self.screen.x,
                self.screen.y,
                self.owner,
                parameters.as_ref().map_or(null(), std::ptr::from_ref),
            )
        }
    }
}

fn screen_origin(owner: HWND) -> Option<POINT> {
    let mut point = POINT::default();
    // SAFETY: the owner is the live GPUI window, and the point is writable.
    (unsafe { ClientToScreen(owner, &mut point) } != 0).then_some(point)
}

fn build(entries: &[Entry], choices: &mut Vec<usize>) -> Option<Menu> {
    // SAFETY: each item label remains valid until AppendMenuW copies it.
    // The parent takes ownership of a submenu only on successful insertion.
    unsafe {
        let handle = CreatePopupMenu();
        if handle.is_null() {
            return None;
        }
        let menu = Menu(handle);
        for entry in entries {
            let ok = match entry {
                Entry::Separator => AppendMenuW(menu.0, MF_SEPARATOR, 0, null()),
                Entry::Submenu { title, entries } => {
                    let submenu = build(entries, choices)?;
                    let title = wide(title.replace('&', "&&"));
                    let added = AppendMenuW(menu.0, MF_POPUP, submenu.0 as usize, title.as_ptr());
                    if added != 0 {
                        std::mem::forget(submenu);
                    }
                    added
                }
                Entry::Item { title, enabled, checked, choice } => {
                    choices.push(*choice);
                    let flags = MF_STRING
                        | if *enabled { 0 } else { MF_GRAYED }
                        | if *checked { MF_CHECKED } else { 0 };
                    let title = wide(title.replace('&', "&&"));
                    AppendMenuW(menu.0, flags, choices.len(), title.as_ptr())
                }
            };
            if ok == 0 {
                return None;
            }
        }
        Some(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetMenuItemCount, GetMenuItemID, GetSubMenu,
    };

    #[test]
    fn a_native_submenu_maps_its_item_id_back_to_the_command() {
        let entries = [Entry::Submenu {
            title: "File".into(),
            entries: vec![Entry::Item {
                title: "Open Path…\tCtrl+Alt+O".into(),
                enabled: true,
                checked: false,
                choice: 9,
            }],
        }];
        let mut choices = Vec::new();
        let menu = build(&entries, &mut choices).unwrap();
        assert_eq!(choices, [9]);
        // SAFETY: the parent keeps the submenu alive until `menu` drops.
        unsafe {
            assert_eq!(GetMenuItemCount(menu.0), 1);
            let file = GetSubMenu(menu.0, 0);
            assert_eq!(GetMenuItemCount(file), 1);
            assert_eq!(GetMenuItemID(file, 0), 1);
        }
    }
}
