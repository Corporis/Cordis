//! Windows' common file and folder picker and File Explorer.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_FORCESHOWHIDDEN, FOS_NOCHANGEDIR,
    FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem,
    SHCreateItemFromParsingName, SHOpenFolderAndSelectItems, SHParseDisplayName, SIGDN_FILESYSPATH,
};
use windows::core::PCWSTR;

use super::{active_window, open_with_shell, wide};

pub(super) struct Apartment;

impl Apartment {
    pub(super) fn enter() -> Option<Self> {
        // SAFETY: called on the GUI thread. Both S_OK and S_FALSE need
        // a matching CoUninitialize; a failed call needs none.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()? };
        Some(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances this thread's successful initialization.
        unsafe { CoUninitialize() };
    }
}

pub fn choose_file(start: &Path) -> Option<PathBuf> {
    choose(start, false)
}

pub fn choose_directory(start: &Path) -> Option<PathBuf> {
    choose(start, true)
}

fn choose(start: &Path, folder: bool) -> Option<PathBuf> {
    let _apartment = Apartment::enter()?;
    // SAFETY: the picker is opened on this STA outside a GPUI update and all
    // interfaces are released before the apartment. Shell strings use COM's allocator.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let kind = if folder { FOS_PICKFOLDERS } else { FOS_FILEMUSTEXIST };
        dialog
            .SetOptions(
                FOS_FORCEFILESYSTEM
                    | FOS_FORCESHOWHIDDEN
                    | FOS_NOCHANGEDIR
                    | FOS_PATHMUSTEXIST
                    | kind,
            )
            .ok()?;
        if start.is_dir() {
            let start = wide(start);
            let item: windows::core::Result<IShellItem> =
                SHCreateItemFromParsingName(PCWSTR(start.as_ptr()), None);
            if let Ok(item) = item {
                let _ = dialog.SetFolder(&item);
            }
        }
        let owner = active_window();
        dialog.Show((!owner.is_null()).then_some(HWND(owner))).ok()?;
        let path = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let result = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0.cast()));
        Some(result)
    }
}

pub(crate) fn open_external(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| {
        matches!(
            url.scheme(),
            "http"
                | "https"
                | "vscode"
                | "vscode-insiders"
                | "cursor"
                | "windsurf"
                | "zed"
                | "jetbrains"
        ) && open_with_shell(url.as_str())
    })
}

pub(crate) fn open_folder(path: &Path) -> bool {
    path.is_dir() && open_with_shell(path)
}

pub(crate) fn reveal_file(path: &str) -> bool {
    let Ok(path) = super::local_shelf::native_path(path) else { return false };
    if !path.exists() {
        return false;
    }
    let Some(_apartment) = Apartment::enter() else { return false };
    let path = wide(&path);
    // SAFETY: a successful parse returns a COM-owned absolute item ID
    // list. With zero child items Explorer selects that item in its parent.
    unsafe {
        let mut item = null_mut();
        if SHParseDisplayName(PCWSTR(path.as_ptr()), None, &mut item, 0, None).is_err() {
            return false;
        }
        let shown = SHOpenFolderAndSelectItems(item, None, 0).is_ok();
        CoTaskMemFree(Some(item.cast()));
        shown
    }
}
