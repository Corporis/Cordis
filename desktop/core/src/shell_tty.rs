//! The far-side tty of a remote tab's shell (the Mac `ShellTTY`).
//!
//! A local shell's name is its pty. A remote shell's pty is on the far
//! side, which this process never sees: a russh channel and `ssh -tt` both
//! leave the session's terminal name empty. Without it a plugin cannot tell
//! that the tab's own shell is already, say, a tmux client — and covers it
//! with a second one, typed into whatever runs there.
//!
//! The command that lists processes is another channel on the same
//! connection, so the shell is a sibling session under that connection's
//! `sshd`. Two siblings are told apart by size; a plugin's panes, which are
//! the size of the client showing them, are left out. What cannot be told
//! apart is not guessed.

use tether_plugin::terminal_name;

/// Its own pid, then the process table, between markers a banner cannot
/// forge into a pid line.
pub const LIST_COMMAND: &str = "printf '%s\\n' \"TETHER-TTY $$\"; ps -ax -o pid= -o ppid= -o tty=; printf '%s\\n' TETHER-TTY-END";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    pid: u32,
    parent: u32,
    tty: Option<String>,
}

/// Device paths of the other interactive sessions on this connection,
/// sorted. Empty when the table does not contain this command: guessing a
/// tty from a banner is worse than none.
pub fn candidates(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let Some(start) = lines.iter().position(|line| line.starts_with("TETHER-TTY ")) else {
        return Vec::new();
    };
    let Some(end) = lines.iter().position(|line| *line == "TETHER-TTY-END") else {
        return Vec::new();
    };
    if start >= end {
        return Vec::new();
    }
    let Ok(pid) = lines[start]["TETHER-TTY ".len()..].trim().parse::<u32>() else {
        return Vec::new();
    };
    let rows: Vec<Row> = lines[start + 1..end].iter().filter_map(|line| parse(line)).collect();
    devices(pid, &rows)
}

fn parse(line: &str) -> Option<Row> {
    let mut parts = line.split_whitespace();
    let pid = parts.next()?.parse().ok()?;
    let parent = parts.next()?.parse().ok()?;
    let tty = device(parts.next()?);
    Some(Row { pid, parent, tty })
}

/// The one candidate whose pty is this view. Two of the same size is not
/// a guess: another terminal on this connection may be the same shape.
pub fn choose(
    candidates: &[String],
    sizes: &[(String, u16, u16)],
    columns: u16,
    rows: u16,
) -> Option<String> {
    let matching: Vec<&String> = candidates
        .iter()
        .filter(|tty| {
            sizes.iter().any(|(sized, c, r)| sized == *tty && *c == columns && *r == rows)
        })
        .collect();
    (matching.len() == 1).then(|| matching[0].clone())
}

/// `stty size` per device, as the size command prints it: the device,
/// rows, then columns. Answers as `(device, columns, rows)`.
pub fn parse_sizes(text: &str) -> Vec<(String, u16, u16)> {
    text.lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            let [path, rows, columns] = parts[..] else { return None };
            if !is_device(path) {
                return None;
            }
            Some((path.to_owned(), columns.parse().ok()?, rows.parse().ok()?))
        })
        .collect()
}

/// `None` unless every path is a pty name this parser would emit. The
/// names go into a shell command, and a process table is not a place to
/// trust a string that merely looks like a path.
pub fn size_command(devices: &[String]) -> Option<String> {
    if devices.is_empty() || !devices.iter().all(|device| is_device(device)) {
        return None;
    }
    let names: Vec<String> = devices.iter().map(|device| format!("'{device}'")).collect();
    Some(format!(
        "for t in {}; do size=$(stty -F \"$t\" size 2>/dev/null || stty -f \"$t\" size 2>/dev/null) || continue; printf '%s %s\\n' \"$t\" \"$size\"; done",
        names.join(" ")
    ))
}

/// Drops a plugin's panes from a process-table guess. Spellings differ
/// (`pts/8`, `/dev/pts/8`); both name one device.
pub fn excluding(candidates: &[String], panes: &[String]) -> Vec<String> {
    let panes: Vec<String> = panes.iter().map(|pane| terminal_name::canonical(pane)).collect();
    candidates
        .iter()
        .filter(|candidate| !panes.contains(&terminal_name::canonical(candidate)))
        .cloned()
        .collect()
}

fn device(tty: &str) -> Option<String> {
    if matches!(tty, "?" | "??" | "-") {
        return None;
    }
    let path = if tty.starts_with('/') { tty.to_owned() } else { format!("/dev/{tty}") };
    is_device(&path).then_some(path)
}

fn is_device(path: &str) -> bool {
    ["/dev/pts/", "/dev/ttys"].iter().any(|prefix| {
        path.strip_prefix(prefix)
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
    })
}

/// The ptys under the nearest ancestor of `own` — the listing command —
/// that has any outside `own`'s own subtree: the sibling sessions of
/// this connection, not those of every connection on the machine.
fn devices(own: u32, rows: &[Row]) -> Vec<String> {
    use std::collections::{BTreeSet, HashMap, HashSet};
    if !rows.iter().any(|row| row.pid == own) {
        return Vec::new();
    }
    let mut parent_of = HashMap::new();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut tty_of = HashMap::new();
    for row in rows {
        parent_of.insert(row.pid, row.parent);
        children.entry(row.parent).or_default().push(row.pid);
        if let Some(tty) = &row.tty {
            tty_of.insert(row.pid, tty.clone());
        }
    }
    let mut subtree = HashSet::from([own]);
    let mut stack = vec![own];
    while let Some(pid) = stack.pop() {
        for child in children.get(&pid).into_iter().flatten() {
            if subtree.insert(*child) {
                stack.push(*child);
            }
        }
    }
    let mut ancestors = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor = own;
    while let Some(parent) = parent_of.get(&cursor).copied() {
        if !seen.insert(parent) || ancestors.len() >= 32 {
            break;
        }
        ancestors.push(parent);
        cursor = parent;
    }
    for ancestor in ancestors {
        let mut found = BTreeSet::new();
        let mut walked = HashSet::new();
        let mut walk = vec![ancestor];
        while let Some(pid) = walk.pop() {
            if !walked.insert(pid) {
                continue;
            }
            if !subtree.contains(&pid)
                && let Some(tty) = tty_of.get(&pid)
            {
                found.insert(tty.clone());
            }
            walk.extend(children.get(&pid).into_iter().flatten().copied());
        }
        if !found.is_empty() {
            return found.into_iter().collect();
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sibling_pty_on_this_connection_is_the_shell() {
        let text = "last login: somewhere\n\
                    TETHER-TTY 3002\n\
                    1     0 ?\n\
                    2000  1000 ?\n\
                    2001  2000 ?\n\
                    2002  2001 pts/5\n\
                    3001  2000 ?\n\
                    3002  3001 ??\n\
                    3003  3002 ?\n\
                    TETHER-TTY-END\n";
        assert_eq!(candidates(text), ["/dev/pts/5"]);
        assert!(candidates("TETHER-TTY 9\n1 0 pts/1\nTETHER-TTY-END\n").is_empty());
        assert!(candidates("no markers").is_empty());
    }

    #[test]
    fn one_pty_of_this_size_is_this_shell_two_is_not_a_guess() {
        let both = ["/dev/pts/5".to_owned(), "/dev/pts/8".to_owned()];
        let sizes = [("/dev/pts/5".to_owned(), 120, 40), ("/dev/pts/8".to_owned(), 80, 24)];
        assert_eq!(choose(&both, &sizes, 120, 40).as_deref(), Some("/dev/pts/5"));
        let tied = [("/dev/pts/5".to_owned(), 120, 40), ("/dev/pts/8".to_owned(), 120, 40)];
        assert_eq!(choose(&both, &tied, 120, 40), None);
        assert_eq!(choose(&both, &[], 120, 40), None);
    }

    #[test]
    fn stty_s_rows_then_columns_are_read() {
        let sizes = parse_sizes("/dev/pts/5 40 120\n/tmp/x 1 2\ngarbage\n");
        assert_eq!(sizes, [("/dev/pts/5".to_owned(), 120, 40)]);
    }

    #[test]
    fn a_pane_is_not_this_shell_whatever_spelling_the_listing_used() {
        let found = ["/dev/pts/5".to_owned(), "/dev/pts/8".to_owned()];
        assert_eq!(excluding(&found, &["pts/8".into()]), ["/dev/pts/5"]);
        let mac = ["/dev/ttys004".to_owned(), "/dev/ttys005".to_owned()];
        assert_eq!(excluding(&mac, &["s005".into()]), ["/dev/ttys004"]);
        assert_eq!(excluding(&found[..1], &[]), ["/dev/pts/5"]);
    }

    #[test]
    fn stty_is_only_asked_about_pty_names_the_parser_emits() {
        let command = size_command(&["/dev/pts/5".into(), "/dev/ttys003".into()]).unwrap();
        assert!(command.contains("'/dev/pts/5'") && command.contains("'/dev/ttys003'"));
        assert_eq!(size_command(&["/dev/pts/5".into(), "/tmp/x".into()]), None);
        assert_eq!(size_command(&[]), None);
    }
}
