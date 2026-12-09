//! Promotes a file drag to the Windows Shell when it leaves the workspace.

use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use gpui::{App, Window};
use windows::Win32::Foundation::{E_INVALIDARG, HWND};
use windows::Win32::System::Com::{CoTaskMemFree, IDataObject};
use windows::Win32::System::Ole::{DROPEFFECT_COPY, OleInitialize, OleUninitialize};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, SHCreateShellItemArrayFromIDLists, SHDoDragDrop, SHParseDisplayName,
};
use windows::core::{Error, PCWSTR, Result};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, ReleaseCapture, VK_LBUTTON, VK_RBUTTON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, IsWindow, SM_SWAPBUTTON};

struct Ole;

impl Ole {
    fn enter() -> Result<Self> {
        // SAFETY: this runs on the window thread and is balanced by OleUninitialize.
        unsafe { OleInitialize(None)? };
        Ok(Self)
    }
}

impl Drop for Ole {
    fn drop(&mut self) {
        // SAFETY: this balances a successful OleInitialize on the same thread.
        unsafe { OleUninitialize() };
    }
}

struct ItemId(*mut ITEMIDLIST);

impl ItemId {
    fn parse(path: &Path) -> Result<Self> {
        let wide = super::wide(path);
        if !path.is_absolute() || wide[..wide.len() - 1].contains(&0) {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let mut item = Self(null_mut());
        // SAFETY: the name is terminated and the output lives through the call.
        unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut item.0, 0, None)? };
        Ok(item)
    }
}

impl Drop for ItemId {
    fn drop(&mut self) {
        // SAFETY: Shell item IDs returned by SHParseDisplayName are COM allocations.
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

fn data_object(paths: &[PathBuf]) -> Result<IDataObject> {
    let items = paths.iter().map(|path| ItemId::parse(path)).collect::<Result<Vec<_>>>()?;
    let ids: Vec<_> = items.iter().map(|item| item.0.cast_const()).collect();
    // SAFETY: each item ID remains owned by this scope while the Shell builds the array.
    unsafe { SHCreateShellItemArrayFromIDLists(&ids)?.BindToHandler(None, &BHID_DataObject) }
}

pub(crate) fn start_file_drag(window: &Window, cx: &App, paths: Vec<PathBuf>) {
    let Some(hwnd) = super::hwnd(window) else { return };
    // The Shell runs a nested message loop. Leave GPUI's current event before
    // calling it so the window is free to handle messages during the drag.
    cx.foreground_executor()
        .spawn(async move {
            // SAFETY: querying mouse state and validating the window do not retain its handle.
            let held = unsafe {
                let button =
                    if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
                IsWindow(hwnd) != 0 && GetAsyncKeyState(i32::from(button)) < 0
            };
            if held && let Err(error) = drag(hwnd, &paths) {
                eprintln!("cordis-desktop: Windows file drag: {error}");
            }
        })
        .detach();
}

fn drag(hwnd: windows_sys::Win32::Foundation::HWND, paths: &[PathBuf]) -> Result<()> {
    let _ole = Ole::enter()?;
    let object = data_object(paths)?;
    // SAFETY: the live owner is on this thread. Release only its existing
    // GPUI capture and let the Shell manage the native drag until it returns.
    unsafe {
        if GetCapture() == hwnd {
            ReleaseCapture();
        }
        SHDoDragDrop(Some(HWND(hwnd)), &object, None, DROPEFFECT_COPY)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::fs;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, CoCreateInstance, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL,
    };
    use windows::Win32::System::Ole::{CF_HDROP, ReleaseStgMedium};
    use windows::Win32::UI::Shell::{
        DragQueryFileW, FOF_NO_UI, FileOperation, HDROP, IFileOperation, IShellItem,
        SHCreateItemFromParsingName,
    };

    #[test]
    fn the_shell_data_object_carries_files_from_different_folders() {
        let _ole = Ole::enter().unwrap();
        let desktop = Path::new(env!("CARGO_MANIFEST_DIR"));
        let paths = [desktop.join("Cargo.toml"), desktop.parent().unwrap().join("Cargo.toml")];
        let object = data_object(&paths).unwrap();
        let format = FORMATETC {
            cfFormat: CF_HDROP.0,
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
            ..Default::default()
        };
        // SAFETY: the test owns the returned medium and releases it after reading.
        let dropped = unsafe {
            let mut medium = object.GetData(&format).unwrap();
            let handle = HDROP(medium.u.hGlobal.0);
            let count = DragQueryFileW(handle, u32::MAX, None);
            let mut dropped = Vec::new();
            for index in 0..count {
                let length = DragQueryFileW(handle, index, None);
                let mut path = vec![0; length as usize + 1];
                DragQueryFileW(handle, index, Some(&mut path));
                dropped.push(PathBuf::from(OsString::from_wide(&path[..length as usize])));
            }
            ReleaseStgMedium(&mut medium);
            dropped
        };
        assert_eq!(dropped, paths);
    }

    #[test]
    fn the_shell_copies_the_full_drag_selection() {
        struct Scratch(PathBuf);

        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let root =
            std::env::temp_dir().join(format!("cordis-explorer-drop-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let scratch = Scratch(root);
        let first = scratch.0.join("source-a");
        let second = scratch.0.join("source-b");
        let destination = scratch.0.join("destination");
        for directory in [&first, &second, &destination] {
            fs::create_dir(directory).unwrap();
        }
        let paths = [first.join("first report.txt"), second.join("第二个.txt")];
        let contents = ["first file", "second file"];
        for (path, content) in paths.iter().zip(contents) {
            fs::write(path, content).unwrap();
        }

        let _ole = Ole::enter().unwrap();
        let object = data_object(&paths).unwrap();
        let name = super::super::wide(&destination);
        // SAFETY: the name is terminated. The COM objects live on this OLE thread.
        unsafe {
            let folder: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)
                .expect("open the destination Shell item");
            let operation: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)
                    .expect("create a Shell file operation");
            operation.SetOperationFlags(FOF_NO_UI).unwrap();
            operation.CopyItems(&object, &folder).expect("queue the drag data for copying");
            operation.PerformOperations().expect("copy the selection using the Shell");
            assert!(!operation.GetAnyOperationsAborted().unwrap().as_bool());
        }

        for (source, content) in paths.iter().zip(contents) {
            let copy = destination.join(source.file_name().unwrap());
            assert_eq!(fs::read_to_string(&copy).expect("read the Shell copy"), content);
            assert_eq!(fs::read_to_string(source).expect("read the original file"), content);
        }
    }
}
