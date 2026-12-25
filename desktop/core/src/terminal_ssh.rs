//! Who asks, when a question arrives from a terminal here (`askpass`).
//!
//! Nothing the question says about itself is believed: any program of this
//! account can write to the socket. What the system says about the process
//! at the other end is: it must be Cordis's own relay, started by the
//! system's `ssh`, and that `ssh`'s command line says where it goes.

use std::path::{Path, PathBuf};

use crate::ssh_command::SshCommand;

/// An `ssh` waiting for an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asking {
    pub command: SshCommand,
    /// This run of it, told from a later process with the same number.
    pub run: (u32, u64),
}

struct Process {
    parent: u32,
    started: u64,
}

/// The `ssh` behind `peer`, the process at the other end of the socket:
/// `relay` run directly by `ssh`. `None` for anything else.
pub fn asking(peer: u32, relay: &Path, ssh: &Path) -> Option<Asking> {
    same_file(&program(peer)?, relay).then_some(())?;
    let parent = process(peer)?.parent;
    let started = process(parent)?.started;
    same_file(&program(parent)?, ssh).then_some(())?;
    let command = SshCommand::parse(arguments(parent)?.get(1..)?)?;
    // Still the same process after it was read.
    (process(parent)?.started == started).then_some(Asking { command, run: (parent, started) })
}

fn same_file(one: &Path, other: &Path) -> bool {
    match (one.canonicalize(), other.canonicalize()) {
        (Ok(one), Ok(other)) => one == other,
        _ => false,
    }
}

fn process(pid: u32) -> Option<Process> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
    let pid = i32::try_from(pid).ok()?;
    // SAFETY: `info` is a writable buffer of exactly `size` bytes.
    let wrote = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size)
    };
    if wrote != size {
        return None;
    }
    // SAFETY: a full-size write initialised the struct.
    let info = unsafe { info.assume_init() };
    let started = info.pbi_start_tvsec.wrapping_mul(1_000_000).wrapping_add(info.pbi_start_tvusec);
    Some(Process { parent: info.pbi_ppid, started })
}

/// The file a process runs, as the kernel knows it.
fn program(pid: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut path = vec![0u8; usize::try_from(libc::PROC_PIDPATHINFO_MAXSIZE).ok()?];
    let room = u32::try_from(path.len()).ok()?;
    // SAFETY: `path` is a writable buffer of `room` bytes.
    let length =
        unsafe { libc::proc_pidpath(i32::try_from(pid).ok()?, path.as_mut_ptr().cast(), room) };
    let length = usize::try_from(length).ok().filter(|length| *length > 0)?;
    path.truncate(length);
    Some(std::ffi::OsString::from_vec(path).into())
}

/// A process's arguments, its own name first (`KERN_PROCARGS2`).
fn arguments(pid: u32) -> Option<Vec<String>> {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, i32::try_from(pid).ok()?];
    let mut size = 0;
    // SAFETY: a null buffer asks for the size alone, written to `size`.
    let sized = unsafe {
        libc::sysctl(name.as_mut_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0)
    };
    if sized != 0 {
        return None;
    }
    let mut buffer = vec![0u8; size];
    // SAFETY: `buffer` is a writable buffer of `size` bytes.
    let read = unsafe {
        let into = buffer.as_mut_ptr().cast();
        libc::sysctl(name.as_mut_ptr(), 3, into, &mut size, std::ptr::null_mut(), 0)
    };
    if read != 0 {
        return None;
    }
    buffer.truncate(size);
    split_arguments(&buffer)
}

/// `KERN_PROCARGS2`'s layout: how many arguments, the program's path, the
/// padding after it, the arguments, then the environment, which is not read.
fn split_arguments(buffer: &[u8]) -> Option<Vec<String>> {
    let (count, rest) = buffer.split_first_chunk::<4>()?;
    let count = usize::try_from(i32::from_ne_bytes(*count)).ok()?;
    let path = rest.iter().position(|byte| *byte == 0)?;
    let padding = rest[path..].iter().position(|byte| *byte != 0)?;
    let arguments: Vec<String> = rest[path + padding..]
        .split(|byte| *byte == 0)
        .take(count)
        .map(|argument| String::from_utf8(argument.to_vec()).ok())
        .collect::<Option<_>>()?;
    (arguments.len() == count).then_some(arguments)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_end_where_the_environment_begins() {
        let mut buffer = 3i32.to_ne_bytes().to_vec();
        buffer.extend(b"/usr/bin/ssh\0\0\0\0ssh\0-N\0lab\0SECRET=1\0");
        assert_eq!(split_arguments(&buffer).unwrap(), ["ssh", "-N", "lab"]);
        assert_eq!(split_arguments(&buffer[..20]), None);
        assert_eq!(split_arguments(&[]), None);
    }

    #[test]
    fn a_running_process_is_read_and_one_that_is_not_the_relay_is_refused() {
        let mut child =
            std::process::Command::new("/bin/sleep").arg("5").spawn().expect("sleep runs");
        let pid = child.id();
        assert_eq!(program(pid).unwrap(), Path::new("/bin/sleep"));
        assert_eq!(arguments(pid).unwrap(), ["/bin/sleep", "5"]);
        assert_eq!(process(pid).unwrap().parent, std::process::id());
        let ssh = Path::new("/usr/bin/ssh");
        assert_eq!(asking(pid, Path::new("/bin/cat"), ssh), None);
        // The right program, run by something that is not ssh.
        assert_eq!(asking(pid, Path::new("/bin/sleep"), ssh), None);
        let _ = child.kill();
        let _ = child.wait();
    }
}
