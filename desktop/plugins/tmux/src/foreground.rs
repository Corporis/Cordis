//! Whether a remote shell waits at its prompt, read from its tty.
//!
//! The host can tell for a local shell. For a remote one, once its tty is
//! known, the far side's process table says the same thing: the terminal's
//! foreground group is the shell's own group while the prompt waits.

use cordis_plugin::Lease;

use crate::commands::quote;

/// `ps` for the processes on `tty`, by group, the terminal's foreground
/// group and state: columns both procps and BSD `ps` print.
pub(crate) fn command(tty: &str) -> Option<String> {
    let device = tty.trim().strip_prefix("/dev/").unwrap_or(tty.trim());
    let valid = !device.is_empty()
        && device.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'/');
    valid
        .then(|| quote(device))
        .flatten()
        .map(|device| format!("ps -o pgid= -o tpgid= -o stat= -t {device}"))
}

/// `Some(true)` when the shell's group is in front, `Some(false)` when
/// another is, `None` when the listing cannot say.
///
/// The shell is the session leader, the one process `ps` marks `s`: what a
/// prompt leaves running on the tty after its parent is gone is not.
pub(crate) fn shell_in_front(listing: &str) -> Option<bool> {
    let mut leaders = listing.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        let group = fields.next()?.parse::<i64>().ok()?;
        let foreground = fields.next()?.parse::<i64>().ok()?;
        fields.next()?.get(1..)?.contains('s').then_some((group, foreground))
    });
    let (group, foreground) = leaders.next()?;
    if leaders.next().is_some() {
        return None;
    }
    (foreground > 0).then_some(foreground == group)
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
        // bash, nothing running.
        assert_eq!(shell_in_front(" 1001  1001 Ss+\n"), Some(true));
        // Claude Code (node) started from it, in its own group.
        let busy = " 1001  1200 Ss\n 1200  1200 Sl+\n 1200  1200 S+\n";
        assert_eq!(shell_in_front(busy), Some(false));
        // A prompt's helper that outlived its parent, and zsh on a Mac.
        assert_eq!(shell_in_front(" 1001  1001 Ss+\n 1100  1001 SNl\n"), Some(true));
        assert_eq!(shell_in_front(""), None);
        assert_eq!(shell_in_front("garbage\n"), None);
        // No leader, or two: not a guess.
        assert_eq!(shell_in_front(" 1200  1200 S+\n"), None);
        assert_eq!(shell_in_front(" 1 1 Ss\n 2 1 Ss\n"), None);
    }

    #[test]
    fn only_a_device_name_reaches_the_command() {
        assert_eq!(
            command("/dev/pts/5").as_deref(),
            Some("ps -o pgid= -o tpgid= -o stat= -t 'pts/5'")
        );
        assert_eq!(
            command("ttys004").as_deref(),
            Some("ps -o pgid= -o tpgid= -o stat= -t 'ttys004'")
        );
        assert_eq!(command("pts/5; rm -rf ~"), None);
        assert_eq!(command(""), None);
    }
}
