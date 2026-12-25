//! Relay a second launch to the workspace that already owns this executable.

use std::io;
use std::marker::PhantomData;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, SetLastError, WAIT_ABANDONED, WAIT_FAILED,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumWindows, GetPropW, GetWindowThreadProcessId, RemovePropW,
    SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT, SendMessageTimeoutW, SetPropW, WM_COPYDATA,
};

use super::wide;
use crate::platform::Command;

const LAUNCH: usize = 0x5445_5448;
const SSH_LINK: usize = 0x5445_5353;
// CreateProcessW accepts at most 32,767 UTF-16 code units including the NUL.
const MAX_LAUNCH_BYTES: usize = 3 * 32_767;
const STARTUP_WAIT: Duration = Duration::from_secs(8);

/// Held by the main thread through the entire GUI run.
pub(crate) struct Instance(OwnedHandle, PhantomData<*mut ()>);

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: this guard remains on the thread that acquired the mutex.
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

fn name() -> io::Result<String> {
    let exe = std::env::current_exe()?;
    let path = exe.canonicalize().unwrap_or(exe);
    let mut digest = Sha256::new();
    for unit in path.as_os_str().encode_wide() {
        digest.update(unit.to_le_bytes());
    }
    Ok(format!("Cordis.Workspace.{}", cordis_desktop_core::library::hex(&digest.finalize())))
}

#[derive(Clone, Copy)]
pub(crate) enum Launch<'a> {
    Workspace(Option<&'a str>),
    SshLink(&'a str),
}

/// Ownership is atomic. If the owner quits during startup, a waiter may become
/// the owner without losing the request.
pub(crate) fn claim_instance(launch: Launch<'_>) -> io::Result<Option<Instance>> {
    claim(&name()?, launch)
}

fn claim(name: &str, launch: Launch<'_>) -> io::Result<Option<Instance>> {
    let mutex_name = wide(format!(r"Local\{name}"));
    // SAFETY: the name is NUL terminated. The handle is private to this process.
    let (raw, status) = unsafe {
        SetLastError(0);
        let raw = CreateMutexW(null(), 1, mutex_name.as_ptr());
        (raw, GetLastError())
    };
    if raw.is_null() {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    // SAFETY: CreateMutexW returned a new owned handle.
    let mutex = unsafe { OwnedHandle::from_raw_handle(raw) };
    if status != ERROR_ALREADY_EXISTS {
        return Ok(Some(Instance(mutex, PhantomData)));
    }
    let property = wide(name);
    let deadline = Instant::now() + STARTUP_WAIT;
    loop {
        // SAFETY: the launch thread has no window yet, and the handle is live.
        let waited = unsafe { WaitForSingleObject(raw, 0) };
        match waited {
            WAIT_OBJECT_0 | WAIT_ABANDONED => return Ok(Some(Instance(mutex, PhantomData))),
            WAIT_TIMEOUT => {}
            WAIT_FAILED => return Err(io::Error::last_os_error()),
            _ => return Err(io::Error::other("Unexpected result from the Cordis instance mutex")),
        }
        if let Some(window) = existing_window(&property) {
            match forward(window, launch) {
                Ok(()) => return Ok(None),
                Err(error) if existing_window(&property) == Some(window) => return Err(error),
                Err(_) => {} // It closed during delivery. Try to take its place.
            }
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The Cordis window is still starting",
            ));
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// Publish only after the workspace can accept and queue activation messages.
pub(super) fn publish(window: HWND) -> io::Result<Vec<u16>> {
    let property = wide(name()?);
    // SAFETY: the workspace owns this HWND, and the property name is NUL terminated.
    if unsafe { SetPropW(window, property.as_ptr(), 1 as _) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(property)
}

pub(super) fn unpublish(window: HWND, property: &[u16]) {
    // SAFETY: the owning window is in WM_NCDESTROY and the name is NUL terminated.
    unsafe { RemovePropW(window, property.as_ptr()) };
}

fn existing_window(property: &[u16]) -> Option<HWND> {
    struct Search<'a> {
        property: &'a [u16],
        found: Option<HWND>,
    }
    unsafe extern "system" fn inspect(window: HWND, data: LPARAM) -> i32 {
        // SAFETY: EnumWindows runs the callback synchronously with a live Search.
        let search = unsafe { &mut *(data as *mut Search<'_>) };
        if unsafe { GetPropW(window, search.property.as_ptr()) }.is_null() {
            return 1;
        }
        search.found = Some(window);
        0
    }
    let mut search = Search { property, found: None };
    // SAFETY: inspect borrows the stack object only until enumeration returns.
    unsafe { EnumWindows(Some(inspect), (&raw mut search) as LPARAM) };
    search.found
}

fn forward(window: HWND, launch: Launch<'_>) -> io::Result<()> {
    let (kind, text) = match launch {
        Launch::Workspace(host) => (LAUNCH, host.unwrap_or_default()),
        Launch::SshLink(link) => (SSH_LINK, link),
    };
    let bytes = text.as_bytes();
    if decode_request(kind, bytes).is_none() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Invalid Cordis launch request"));
    }
    let data = COPYDATASTRUCT {
        dwData: kind,
        cbData: bytes.len() as u32,
        lpData: if bytes.is_empty() { null_mut() } else { bytes.as_ptr().cast_mut().cast() },
    };
    let mut accepted = 0;
    // SAFETY: the payload and result remain live across the synchronous message.
    let sent = unsafe {
        let mut process = 0;
        if GetWindowThreadProcessId(window, &mut process) != 0 && process != 0 {
            AllowSetForegroundWindow(process);
        }
        SendMessageTimeoutW(
            window,
            WM_COPYDATA,
            0,
            (&raw const data) as LPARAM,
            SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            2000,
            &mut accepted,
        )
    };
    if sent == 0 || accepted == 0 {
        return Err(io::Error::other("The running Cordis window did not accept the launch"));
    }
    Ok(())
}

fn decode(bytes: &[u8]) -> Option<Option<String>> {
    if bytes.is_empty() {
        return Some(None);
    }
    let name = std::str::from_utf8(bytes).ok()?;
    (bytes.len() <= MAX_LAUNCH_BYTES && !name.trim().is_empty() && !name.contains('\0'))
        .then(|| Some(name.to_owned()))
}

fn decode_request(kind: usize, bytes: &[u8]) -> Option<Option<Command>> {
    if bytes.len() > MAX_LAUNCH_BYTES {
        return None;
    }
    match kind {
        LAUNCH => decode(bytes).map(|name| name.map(Command::OpenNamedHost)),
        SSH_LINK => super::ssh_link::destination(std::str::from_utf8(bytes).ok()?)
            .map(|destination| Some(Command::OpenDestination(destination))),
        _ => None,
    }
}

/// Read a WM_COPYDATA payload while Win32's copy is valid.
pub(super) unsafe fn request(lparam: LPARAM) -> Option<Option<Command>> {
    // SAFETY: the subclass calls this only during synchronous WM_COPYDATA.
    let data = unsafe { (lparam as *const COPYDATASTRUCT).as_ref()? };
    let length = data.cbData as usize;
    if length > MAX_LAUNCH_BYTES {
        return None;
    }
    if length == 0 {
        return decode_request(data.dwData, &[]);
    }
    if data.lpData.is_null() {
        return None;
    }
    // SAFETY: Win32 supplies a readable buffer of cbData bytes for this message.
    decode_request(data.dwData, unsafe { std::slice::from_raw_parts(data.lpData.cast(), length) })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::process::{Child, Command};
    use std::rc::Rc;

    use gpui::{AppContext, AsyncApp, Empty, WindowOptions};
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SW_HIDE, ShowWindow};

    use super::*;

    const MODE: &str = "CORDIS_RELAUNCH_TEST_MODE";
    const HOST: &str = "Lab 配置";
    const LINK: &str = "ssh://roy@[2001:db8::1]:2222";

    #[test]
    fn relaunch_names_are_bounded_and_keep_unicode_and_spaces() {
        assert_eq!(decode(&[]), Some(None));
        assert_eq!(decode(HOST.as_bytes()), Some(Some(HOST.into())));
        assert_eq!(decode(b"\0lab"), None);
        assert_eq!(decode(b"  "), None);
        assert_eq!(decode(&[0xFF]), None);
        assert_eq!(decode(&vec![b'a'; MAX_LAUNCH_BYTES + 1]), None);
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn a_second_process_reveals_the_workspace_and_forwards_hosts_and_ssh_links() {
        match std::env::var(MODE).as_deref() {
            Ok("workspace") => verify_workspace(),
            Ok("reveal") => assert!(claim_instance(Launch::Workspace(None)).unwrap().is_none()),
            Ok("host") => assert!(claim_instance(Launch::Workspace(Some(HOST))).unwrap().is_none()),
            Ok("link") => assert!(claim_instance(Launch::SshLink(LINK)).unwrap().is_none()),
            _ => {
                let result = child("workspace").wait().unwrap();
                assert!(result.success(), "workspace process exited with {result}");
            }
        }
    }

    fn child(mode: &str) -> Child {
        Command::new(std::env::current_exe().unwrap())
            .args([
                "platform::windows::instance::tests::a_second_process_reveals_the_workspace_and_forwards_hosts_and_ssh_links",
                "--exact",
                "--ignored",
                "--test-threads=1",
            ])
            .env(MODE, mode)
            .spawn()
            .unwrap()
    }

    fn verify_workspace() {
        let _owner = claim_instance(Launch::Workspace(None))
            .unwrap()
            .expect("the first launch owns the workspace");
        let outcome = Rc::new(RefCell::new(None));
        let completed = outcome.clone();
        gpui_platform::application().run(move |cx| {
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            crate::settings_window::corporis_window::open_window(
                WindowOptions { show: false, focus: false, ..Default::default() },
                cx,
                |_, cx| cx.new(|_| Empty),
                move |opened, cx| {
                    let handle = opened.unwrap();
                    // Start the second process before publishing the HWND, once GPU initialization has finished.
                    let early = child("reveal");
                    let window = handle
                        .update(cx, |_, window, cx| {
                            super::super::quick::attach(window, cx);
                            super::super::hwnd(window).unwrap()
                        })
                        .unwrap();
                    assert_eq!(existing_window(&wide(name().unwrap())), Some(window));
                    cx.spawn(async move |cx| {
                        let result = verify_relaunches(early, window, cx).await;
                        completed.replace(Some(result));
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    })
                    .detach();
                },
            )
            .detach();
        });
        outcome.borrow_mut().take().expect("the workspace test finished").unwrap();
    }

    async fn verify_relaunches(early: Child, window: HWND, cx: &AsyncApp) -> Result<(), String> {
        wait_for_reveal(early, window, cx).await?;
        // SAFETY: this test owns the workspace HWND and hides it on its UI thread.
        unsafe { ShowWindow(window, SW_HIDE) };
        wait_for_reveal(child("host"), window, cx).await?;

        let next_launch = || async {
            loop {
                let command = crate::platform::NextCommand.await;
                if matches!(
                    command,
                    crate::platform::Command::OpenNamedHost(_)
                        | crate::platform::Command::OpenDestination(_)
                ) {
                    return command;
                }
            }
        };
        let host = tokio::select! {
            command = next_launch() => command,
            _ = cx.background_executor().timer(Duration::from_secs(2)) => return Err("The named launch did not reach the workspace".into()),
        };
        if !matches!(host, crate::platform::Command::OpenNamedHost(name) if name == HOST) {
            return Err("The named launch came through as a different request".into());
        }
        unsafe { ShowWindow(window, SW_HIDE) };
        wait_for_reveal(child("link"), window, cx).await?;
        let link = tokio::select! {
            command = next_launch() => command,
            _ = cx.background_executor().timer(Duration::from_secs(2)) => return Err("The SSH link did not reach the workspace".into()),
        };
        if let crate::platform::Command::OpenDestination(destination) = link
            && destination.host == "2001:db8::1"
            && destination.user.as_deref() == Some("roy")
            && destination.port == Some(2222)
        {
            return Ok(());
        }
        Err("The SSH link came through as a different destination".into())
    }

    async fn wait_for_reveal(
        mut launcher: Child,
        window: HWND,
        cx: &AsyncApp,
    ) -> Result<(), String> {
        let deadline = Instant::now() + STARTUP_WAIT + Duration::from_secs(2);
        loop {
            if let Some(status) = launcher.try_wait().map_err(|error| error.to_string())? {
                if !status.success() {
                    return Err(format!("The second process exited with {status}"));
                }
                // SAFETY: the test window belongs to this process and thread.
                if unsafe { IsWindowVisible(window) } != 0 {
                    return Ok(());
                }
            }
            if Instant::now() >= deadline {
                let _ = launcher.kill();
                let _ = launcher.wait();
                return Err("The existing workspace was not revealed".into());
            }
            cx.background_executor().timer(Duration::from_millis(16)).await;
        }
    }
}
