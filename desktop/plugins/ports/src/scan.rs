//! The scan, and the only reading of its answer.
//!
//! The command is fixed: nothing a host sends is placed into it. A line that
//! is not `port<TAB>name` is dropped; an answer that is too large is refused
//! whole, and the previous list stays.

use std::collections::BTreeSet;

/// Lists the user's own TCP listeners: `ss`, else `/proc`, else `lsof`.
/// `TETHER_PROC_ROOT` points it at a fixture, and only a test sets it.
pub const COMMAND: &str = include_str!("scan.sh");

pub const LIMIT: usize = 64;
pub const BYTE_LIMIT: usize = 8 * 1024;
/// A line longer than this is not one the command writes.
const LINE_LIMIT: usize = 128;
const NAME_LIMIT: usize = 32;

/// One listening port the scan is willing to admit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heard {
    pub port: u16,
    pub name: String,
}

/// `None` when the answer is too large to trust. Bad lines are skipped.
pub fn parse(text: &str) -> Option<Vec<Heard>> {
    if text.len() > BYTE_LIMIT {
        return None;
    }
    let mut heard = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in text.lines() {
        if raw.chars().count() > LINE_LIMIT {
            continue;
        }
        let (first, name) = match raw.split_once('\t') {
            Some((first, rest)) => (first, Some(rest)),
            None => (raw, None),
        };
        let Ok(port) = first.parse::<u16>() else { continue };
        if port < 1024 || !seen.insert(port) {
            continue;
        }
        heard.push(Heard { port, name: name.map_or_else(|| "?".to_owned(), clean) });
        if heard.len() == LIMIT {
            break;
        }
    }
    Some(heard)
}

/// The ports Settings says to leave alone: numbers split by commas or spaces.
pub fn ignored(text: &str) -> BTreeSet<u16> {
    text.split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(|piece| piece.parse::<u16>().ok())
        .filter(|port| *port >= 1024)
        .collect()
}

/// A process name as plain text: no controls, no direction overrides.
fn clean(raw: &str) -> String {
    let kept: String = raw
        .chars()
        .filter(|c| {
            let value = *c as u32;
            !(value < 0x20
                || value == 0x7F
                || (0x202A..=0x202E).contains(&value)
                || (0x2066..=0x2069).contains(&value)
                || value == 0x200E
                || value == 0x200F)
        })
        .collect();
    let text = kept.trim();
    if text.is_empty() { "?".to_owned() } else { text.chars().take(NAME_LIMIT).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(port: u16, name: &str) -> Heard {
        Heard { port, name: name.to_owned() }
    }

    #[test]
    fn a_bad_line_is_skipped_and_the_rest_stand() {
        let text = "nope\n8000\tlab\n\n80\tsshd\n12\tssh\nnot\ta\tport\n";
        assert_eq!(parse(text), Some(vec![heard(8000, "lab")]));
    }

    #[test]
    fn an_answer_past_the_byte_limit_is_refused_whole() {
        assert_eq!(parse(&"8000\tx\n".repeat(2_000)), None);
    }

    #[test]
    fn a_repeated_port_is_one_row_and_a_name_stays_plain_text() {
        let text = "8000\tmo\u{0007}lab\n8000\tother\n9000\tname\u{202E}exe";
        assert_eq!(parse(text), Some(vec![heard(8000, "molab"), heard(9000, "nameexe")]));
    }

    #[test]
    fn ignored_ports_are_numbers_from_1024() {
        assert_eq!(ignored("8000, 9000 80 x,,3000"), BTreeSet::from([3000, 8000, 9000]));
    }

    /// The command itself, over a planted `/proc`: only this user's
    /// listening sockets, and none below 1024.
    #[cfg(unix)]
    #[test]
    fn only_a_socket_this_user_can_see_and_not_a_privileged_one() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("tether-ports-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["net", "10/fd", "11/fd"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F40 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 111 1 0000000000000000 100 0 0 10 0
   1: 00000000:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 222 1 0000000000000000 100 0 0 10 0
   2: 0100007F:1F41 00000000:0000 01 00000000:00000000 00:00000000 00000000  1000        0 333 1 0000000000000000 100 0 0 10 0
   3: 0100007F:2328 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 444 1 0000000000000000 100 0 0 10 0
";
        std::fs::write(root.join("net/tcp"), tcp).unwrap();
        std::fs::write(root.join("10/comm"), "molab\n").unwrap();
        std::fs::write(root.join("11/comm"), "sshd\n").unwrap();
        symlink("socket:[111]", root.join("10/fd/3")).unwrap();
        symlink("socket:[222]", root.join("11/fd/3")).unwrap();
        symlink("socket:[333]", root.join("10/fd/4")).unwrap();
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", COMMAND])
            .env("TETHER_PROC_ROOT", &root)
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(parse(&text), Some(vec![heard(8000, "molab")]));
        assert!(COMMAND.contains("ps -u"));
    }
}
