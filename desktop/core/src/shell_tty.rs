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

use cordis_plugin::terminal_name;

/// Its own pid, then the process table, between markers a banner cannot
/// forge into a pid line; then the size of each terminal its siblings —
/// what the connection's server started — are on ([`listed_sizes`]), so
/// the usual answer takes one command: on a busy server a command can
/// wait seconds before it starts.
pub const LIST_COMMAND: &str = "printf '%s\\n' \"CORDIS-TTY $$\"; ps -ax -o pid= -o ppid= -o tty=; printf '%s\\n' CORDIS-TTY-END; \
for t in $(ps -ax -o ppid= -o tty= | awk -v up=\"$PPID\" '$1 == up && $2 ~ /^(pts\\/|ttys)[0-9]+$/ { print \"/dev/\" $2 }' | sort -u); do \
s=$(stty -F \"$t\" size 2>/dev/null || stty -f \"$t\" size 2>/dev/null) && printf 'CORDIS-SIZE %s %s\\n' \"$t\" \"$s\"; \
done";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    pid: u32,
    parent: u32,
    tty: Option<String>,
}

/// The variable a remote shell is started with, its value that terminal's
/// own: what tells its tty from a sibling's of the same size. A server
/// sets it where its `AcceptEnv` allows `LC_*`, as most do; where it does
/// not, the shell is told apart by size, or not at all.
pub const MARKER: &str = "LC_CORDIS_SESSION";

/// A marker no other shell has.
pub fn new_marker() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// [`LIST_COMMAND`], then the pids whose environment holds `marker`:
/// `/proc` where there is one, `ps -E` elsewhere. `None` for a marker
/// this module did not make, which a command line is no place for.
///
/// Under `/proc` only the listing's siblings are read — what the
/// connection's server started, where a shell is — never every process:
/// a shared login node runs thousands, and reading each one's environment
/// took longer than a plugin waits for the answer.
pub fn marked_command(marker: &str) -> Option<String> {
    let valid = marker.len() == 32 && marker.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !valid {
        return None;
    }
    Some(format!(
        "{LIST_COMMAND}; v='{MARKER}={marker}'; \
         if [ -r /proc/self/environ ]; then \
         for p in $(ps -ax -o pid= -o ppid= | awk -v up=\"$PPID\" '$2 == up {{ print $1 }}'); do \
         grep -qzxF -- \"$v\" \"/proc/$p/environ\" 2>/dev/null && printf 'CORDIS-MARKED %s\\n' \"$p\"; \
         done; \
         else ps -ax -E -ww -o pid= -o command= 2>/dev/null | \
         awk -v v=\" $v\" 'index($0, v) {{ print \"CORDIS-MARKED \" $1 }}'; fi"
    ))
}

/// The tty of the shell [`marked_command`] found: the one marked process
/// with a terminal whose parent is not marked — what it runs, a tmux it
/// started and that tmux's panes inherit the mark, and are left out — and
/// that is not the listing itself. `None` unless exactly one terminal is.
pub fn marked(text: &str) -> Option<String> {
    use std::collections::{BTreeSet, HashSet};
    let (own, rows) = listing(text)?;
    let marked: HashSet<u32> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("CORDIS-MARKED ")?.trim().parse().ok())
        .collect();
    let listing = subtree(own, &rows);
    let ttys: BTreeSet<&String> = rows
        .iter()
        .filter(|row| marked.contains(&row.pid) && !marked.contains(&row.parent))
        .filter(|row| !listing.contains(&row.pid))
        .filter_map(|row| row.tty.as_ref())
        .collect();
    (ttys.len() == 1).then(|| ttys.into_iter().next().cloned()).flatten()
}

/// Device paths of the other interactive sessions on this connection,
/// sorted. Empty when the table does not contain this command: guessing a
/// tty from a banner is worse than none.
pub fn candidates(text: &str) -> Vec<String> {
    match listing(text) {
        Some((own, rows)) => devices(own, &rows),
        None => Vec::new(),
    }
}

/// The listing's own pid and the process table between its markers.
fn listing(text: &str) -> Option<(u32, Vec<Row>)> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let start = lines.iter().position(|line| line.starts_with("CORDIS-TTY "))?;
    let end = lines.iter().position(|line| *line == "CORDIS-TTY-END")?;
    if start >= end {
        return None;
    }
    let pid = lines[start]["CORDIS-TTY ".len()..].trim().parse::<u32>().ok()?;
    let rows = lines[start + 1..end].iter().filter_map(|line| parse(line)).collect();
    Some((pid, rows))
}

/// `own` and every process under it.
fn subtree(own: u32, rows: &[Row]) -> std::collections::HashSet<u32> {
    use std::collections::{HashMap, HashSet};
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for row in rows {
        children.entry(row.parent).or_default().push(row.pid);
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
    subtree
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

/// The sizes [`LIST_COMMAND`] printed after the table, as [`parse_sizes`]
/// answers them.
pub fn listed_sizes(text: &str) -> Vec<(String, u16, u16)> {
    let sized: Vec<&str> =
        text.lines().filter_map(|line| line.trim().strip_prefix("CORDIS-SIZE ")).collect();
    parse_sizes(&sized.join("\n"))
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
    let subtree = subtree(own, rows);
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
                    CORDIS-TTY 3002\n\
                    1     0 ?\n\
                    2000  1000 ?\n\
                    2001  2000 ?\n\
                    2002  2001 pts/5\n\
                    3001  2000 ?\n\
                    3002  3001 ??\n\
                    3003  3002 ?\n\
                    CORDIS-TTY-END\n";
        assert_eq!(candidates(text), ["/dev/pts/5"]);
        assert!(candidates("CORDIS-TTY 9\n1 0 pts/1\nCORDIS-TTY-END\n").is_empty());
        assert!(candidates("no markers").is_empty());
    }

    /// Two shells of one size on one connection: the marked one is this
    /// terminal's. What it runs, a tmux it started, the panes that tmux
    /// inherited the mark with, and the listing itself are not.
    #[test]
    fn the_marked_shell_is_this_terminal_s_whatever_shares_its_mark() {
        let text = "CORDIS-TTY 3002\n\
                    2000  1000 ?\n\
                    2002  2000 pts/5\n\
                    2003  2002 pts/5\n\
                    2010  2000 pts/8\n\
                    2011  2010 pts/8\n\
                    2020     1 ?\n\
                    2021  2020 pts/9\n\
                    3002  2000 ?\n\
                    3003  3002 ?\n\
                    CORDIS-TTY-END\n\
                    CORDIS-MARKED 2010\n\
                    CORDIS-MARKED 2011\n\
                    CORDIS-MARKED 2020\n\
                    CORDIS-MARKED 2021\n\
                    CORDIS-MARKED 3002\n\
                    CORDIS-MARKED 3003\n";
        assert_eq!(marked(text).as_deref(), Some("/dev/pts/8"));
        // Nobody kept the mark: a server that refused it. Not a guess.
        let refused =
            text.lines().filter(|line| !line.starts_with("CORDIS-MARKED")).collect::<Vec<_>>();
        assert_eq!(marked(&refused.join("\n")), None);
        // Two shells with one mark cannot be told apart either.
        let twice = format!("{text}CORDIS-MARKED 2002\n");
        assert_eq!(marked(&twice), None);
    }

    /// Only the listing's siblings are read: a marked process elsewhere —
    /// here a child of a sibling — is not looked at, however many there are.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_mark_is_read_from_the_listing_s_siblings_only() {
        use std::process::{Command, Stdio};
        let marker = new_marker();
        let spawn = |script: &str| {
            Command::new("/bin/sh")
                .args(["-c", script])
                .env(MARKER, &marker)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        };
        let mut sibling = spawn("exec sleep 30");
        let mut nested = spawn("sleep 30 & wait");
        std::thread::sleep(std::time::Duration::from_millis(200));
        let output = Command::new("/bin/sh")
            .args(["-c", &marked_command(&marker).unwrap()])
            .env_remove(MARKER)
            .output()
            .unwrap();
        for child in [&mut sibling, &mut nested] {
            let _ = child.kill();
            let _ = child.wait();
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let marked: Vec<u32> = text
            .lines()
            .filter_map(|line| line.strip_prefix("CORDIS-MARKED ")?.parse().ok())
            .collect();
        assert!(marked.contains(&sibling.id()), "{text}");
        assert!(marked.contains(&nested.id()), "{text}");
        let listed = listing(&text).unwrap().1;
        let nested_children: Vec<u32> =
            listed.iter().filter(|row| row.parent == nested.id()).map(|row| row.pid).collect();
        assert!(!nested_children.is_empty(), "{text}");
        assert!(nested_children.iter().all(|pid| !marked.contains(pid)), "{text}");
    }

    /// The listing sizes its siblings' terminals after the table, so the
    /// usual look is one command; only a device's size is one.
    #[test]
    fn the_listing_s_own_sizes_are_read_after_the_table() {
        let text = "CORDIS-TTY 10\n\
                    1 0 pts/4\n\
                    CORDIS-TTY-END\n\
                    CORDIS-SIZE /dev/pts/4 40 120\n\
                    CORDIS-SIZE /dev/ttys006 24 80\n\
                    CORDIS-SIZE /etc/passwd 24 80\n";
        assert_eq!(
            listed_sizes(text),
            [("/dev/pts/4".to_owned(), 120, 40), ("/dev/ttys006".to_owned(), 80, 24)]
        );
    }

    /// The command runs as written by a POSIX shell: the table between its
    /// markers, the listing itself in it.
    #[cfg(unix)]
    #[test]
    fn the_listing_runs_as_it_says() {
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", LIST_COMMAND])
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        let (own, rows) = listing(&text).expect("a table");
        assert!(rows.iter().any(|row| row.pid == own), "{text}");
    }

    #[test]
    fn only_a_marker_made_here_goes_into_the_command() {
        let marker = new_marker();
        let command = marked_command(&marker).unwrap();
        assert!(command.starts_with(LIST_COMMAND), "{command}");
        assert!(command.contains(&format!("v='{MARKER}={marker}'")), "{command}");
        assert_ne!(new_marker(), marker);
        for refused in ["", "abc", "'; rm -rf ~; '", &"g".repeat(32)] {
            assert_eq!(marked_command(refused), None, "{refused}");
        }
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
