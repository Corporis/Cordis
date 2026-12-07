//! Child commands of the local shell running in ConPTY.

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

/// Shows a command when it is the shell's only direct child. Windows does
/// not expose Unix-style terminal foreground process groups.
pub fn foreground_command(shell: Option<u32>) -> Option<String> {
    let children = children(shell?)?;
    let [name] = children.as_slice() else { return None };
    Some(name.strip_suffix(".exe").unwrap_or(name).to_owned())
}

/// Treat a running child as busy, including children started in the
/// background. A plugin cannot safely tell which child owns console input.
pub fn shell_waits(shell: Option<u32>) -> Option<bool> {
    children(shell?).map(|children| children.is_empty())
}

fn children(shell: u32) -> Option<Vec<String>> {
    // SAFETY: the snapshot handle belongs to this function. Each iteration
    // receives an initialized entry of the size declared in dwSize.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        let mut children = Vec::new();
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            found |= entry.th32ProcessID == shell;
            if entry.th32ParentProcessID == shell {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&unit| unit == 0)
                    .unwrap_or(entry.szExeFile.len());
                children.push(String::from_utf16_lossy(&entry.szExeFile[..end]));
            }
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        found.then_some(children)
    }
}
