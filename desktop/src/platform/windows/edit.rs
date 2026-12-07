//! Windows services for the shared remote document editor.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, GetLastError, HANDLE, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    GetFileInformationByHandle, SYNCHRONIZE,
};
use windows_sys::Win32::System::Threading::{
    GetProcessId, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use super::{active_window, wide};

pub(crate) fn open_no_follow(options: &mut OpenOptions, path: &Path) -> io::Result<File> {
    let file = options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("The editing copy is no longer a regular file."));
    }
    Ok(file)
}

pub(crate) fn file_stamp(file: &File) -> io::Result<(u64, u64, i64)> {
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the live file handle and the writable information buffer outlive the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let size = double_word(information.nFileSizeHigh, information.nFileSizeLow);
    let file_index = double_word(information.nFileIndexHigh, information.nFileIndexLow);
    let modified = time(information.ftLastWriteTime) as i64;
    Ok((size, file_index, modified))
}

/// Windows sharing modes apply when the copy is opened. The shared writer
/// checks the file ID and contents through its write handle and keeps the
/// bytes it replaces, including saves made by an editor that shares writes.
pub(crate) fn coordinate_file_write<T>(
    path: &Path,
    write: impl Fn(&Path) -> io::Result<T>,
) -> Result<T, String> {
    write(path).map_err(|error| error.to_string())
}

pub(crate) fn edit_service(request: &Value) -> Option<Value> {
    match request["action"].as_str()? {
        "canEditDocument" => Some(json!(kind(Path::new(request["name"].as_str()?)).is_some())),
        "openEditDocument" => {
            let path = PathBuf::from(super::super::windows_path(request["path"].as_str()?));
            let editor = open_editor(&path)?;
            // A shell verb can reuse an existing app and return no process.
            // Keep its working copy until the app can identify its editor.
            Some(json!({"opened": true, "editor": editor.as_deref().unwrap_or("untracked")}))
        }
        "editApplications" => {
            let tracked = request["tracked"].as_array()?;
            let running: Vec<_> =
                tracked.iter().filter_map(Value::as_str).filter(|id| alive(id)).collect();
            Some(json!(running))
        }
        _ => None,
    }
}

enum Kind {
    Text,
    Document,
}

fn kind(path: &Path) -> Option<Kind> {
    let ext =
        path.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "" | "txt" | "text" | "md" | "markdown" | "log" | "csv" | "tsv" | "json" | "jsonl"
        | "toml" | "yaml" | "yml" | "xml" | "ini" | "conf" | "cfg" | "rs" | "c" | "h" | "cpp"
        | "hpp" | "py" | "js" | "ts" | "css" | "html" | "sql" | "env" | "ps1" | "bat" | "cmd"
        | "sh" | "bash" | "zsh" | "fish" | "go" | "java" | "rb" | "php" | "cs" | "swift" | "kt" => {
            Some(Kind::Text)
        }
        "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "png" | "jpeg" | "jpg" | "bmp"
        | "gif" | "tif" | "tiff" | "webp" | "pdf" => Some(Kind::Document),
        _ => None,
    }
}

fn open_editor(path: &Path) -> Option<Option<String>> {
    if !path.is_absolute() {
        return None;
    }
    // Keep this check while choosing the application. In particular a
    // reparse point cannot substitute another file type for the copy.
    let _copy = open_no_follow(OpenOptions::new().read(true), path).ok()?;
    match kind(path)? {
        Kind::Text => {
            // A registered open verb for source code may run the file.
            // Send it as a literal document argument to the system editor.
            let system = PathBuf::from(std::env::var_os("SystemRoot")?);
            if !system.is_absolute() {
                return None;
            }
            let child = std::process::Command::new(system.join("System32").join("notepad.exe"))
                .arg(path)
                .spawn()
                .ok()?;
            Some(process_identity(child.as_raw_handle()))
        }
        Kind::Document => {
            let path = wide(path);
            let verb = wide("open");
            let mut request = SHELLEXECUTEINFOW {
                cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
                hwnd: active_window(),
                lpVerb: verb.as_ptr(),
                lpFile: path.as_ptr(),
                nShow: SW_SHOWNORMAL,
                ..Default::default()
            };
            // SAFETY: the request buffers remain valid through the call.
            // A returned process handle belongs to us and is closed below.
            unsafe {
                if ShellExecuteExW(&mut request) == 0 {
                    return None;
                }
                let process = request.hProcess;
                if process.is_null() {
                    return Some(None);
                }
                let identity = process_identity(process);
                CloseHandle(process);
                Some(identity)
            }
        }
    }
}

fn alive(identity: &str) -> bool {
    let Some((pid, _)) = identity.split_once(':') else { return true };
    let Ok(pid) = pid.parse() else { return true };
    // SAFETY: the process handle is checked and closed on every success path.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid);
        if process.is_null() {
            return GetLastError() != ERROR_INVALID_PARAMETER;
        }
        let running = WaitForSingleObject(process, 0) == WAIT_TIMEOUT
            && process_identity(process).is_none_or(|current| current == identity);
        CloseHandle(process);
        running
    }
}

fn process_identity(process: HANDLE) -> Option<String> {
    let (mut created, mut exited, mut kernel, mut user) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: the caller keeps the handle alive and each output is writable.
    unsafe {
        let pid = GetProcessId(process);
        (pid != 0
            && GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) != 0)
            .then(|| format!("{pid}:{}", time(created)))
    }
}

fn time(value: FILETIME) -> u64 {
    double_word(value.dwHighDateTime, value.dwLowDateTime)
}

fn double_word(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_scripts_use_a_text_editor_and_shell_shortcuts_are_refused() {
        for name in ["source.py", "script.cmd", "Dockerfile"] {
            assert!(matches!(kind(Path::new(name)), Some(Kind::Text)), "{name}");
        }
        assert!(matches!(kind(Path::new("report.DOCX")), Some(Kind::Document)));
        for name in ["readme.txt.lnk", "install.msi", "link.url", "report.docm"] {
            assert!(kind(Path::new(name)).is_none(), "{name}");
        }
    }
}
