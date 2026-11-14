//! Whether a remote shell waits at its prompt, read from its tty.
//!
//! The host can tell for a local shell. For a remote one, once its tty is
//! known, the far side's process table says the same thing: the terminal's
//! foreground group is the shell's own group while the prompt waits.

use tether_plugin::Lease;

use crate::commands::quote;

/// `ps` for the processes on `tty`, by pid, parent, group and the
/// terminal's foreground group: columns both procps and BSD `ps` print.
pub(crate) fn command(tty: &str) -> Option<String> {
    let device = tty.trim().strip_prefix("/dev/").unwrap_or(tty.trim());
    let valid = !device.is_empty()
        && device.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'/');
    valid
        .then(|| quote(device))
        .flatten()
        .map(|device| format!("ps -o pid= -o ppid= -o pgid= -o tpgid= -t {device}"))
}

/// `Some(true)` when the shell's group is in front, `Some(false)` when
/// another is, `None` when the listing cannot say.
///
/// The shell is the one process whose parent is not on the tty — the
/// sshd session it was started under is not.
pub(crate) fn shell_in_front(listing: &str) -> Option<bool> {
    let rows: Vec<[i64; 4]> = listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace().map(|field| field.parse::<i64>().ok());
            Some([fields.next()??, fields.next()??, fields.next()??, fields.next()??])
        })
        .collect();
    let on_tty = |pid: i64| rows.iter().any(|row| row[0] == pid);
    let mut roots = rows.iter().filter(|row| !on_tty(row[1]));
    let shell = roots.next()?;
    if roots.next().is_some() {
        return None;
    }
    let foreground = shell[3];
    (foreground > 0).then_some(foreground == shell[2])
}

/// Asks the far side. `None` when it did not answer.
pub(crate) async fn remote_shell_waits(lease: &dyn Lease, tty: &str) -> Option<bool> {
    let output = lease.execute(command(tty)?).await.ok()?;
    if output.status != Some(0) {
        return None;
    }
    shell_in_front(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_waits_while_the_shell_s_group_is_in_front() {
        // bash under sshd (900), nothing running.
        assert_eq!(shell_in_front(" 1001   900  1001  1001\n"), Some(true));
        // Claude Code (node) started from it, in its own group.
        let busy = " 1001   900  1001  1200\n 1200  1001  1200  1200\n 1201  1200  1200  1200\n";
        assert_eq!(shell_in_front(busy), Some(false));
        assert_eq!(shell_in_front(""), None);
        assert_eq!(shell_in_front("garbage\n"), None);
        // Two roots on one tty: not a guess.
        assert_eq!(shell_in_front(" 1 0 1 1\n 2 0 2 1\n"), None);
    }

    #[test]
    fn only_a_device_name_reaches_the_command() {
        assert_eq!(
            command("/dev/pts/5").as_deref(),
            Some("ps -o pid= -o ppid= -o pgid= -o tpgid= -t 'pts/5'")
        );
        assert_eq!(
            command("ttys004").as_deref(),
            Some("ps -o pid= -o ppid= -o pgid= -o tpgid= -t 'ttys004'")
        );
        assert_eq!(command("pts/5; rm -rf ~"), None);
        assert_eq!(command(""), None);
    }
}
