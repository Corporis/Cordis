//! Where the program in front of a far-side terminal is working, for a
//! relative path it printed. A shell that reports its directory (`OSC 7`)
//! is asked nothing; one that does not is looked up on its connection.
//!
//! The program in front is the terminal's foreground process group's
//! leader — the shell at its prompt, or what it runs, an agent's command
//! line included — and, when none leads, the session's leader, the shell.
//! Its directory is `/proc/<pid>/cwd` on Linux and `lsof`'s `cwd` elsewhere.

/// The line the answer is on, which a banner cannot forge into a path.
const MARK: &str = "TETHER-CWD ";

/// The command that prints `tty`'s foreground directory; `None` for a name
/// that is not a terminal's (`pts/3`, `ttys001`, with or without `/dev/`).
pub fn command(tty: &str) -> Option<String> {
    let tty = tty.strip_prefix("/dev/").unwrap_or(tty);
    let valid = !tty.is_empty()
        && !tty.starts_with('/')
        && !tty.contains("..")
        && tty.chars().all(|character| character.is_ascii_alphanumeric() || character == '/');
    if !valid {
        return None;
    }
    Some(format!(
        "p=$(ps -t '{tty}' -o pid= -o tpgid= -o stat= 2>/dev/null | \
         awk '$1 == $2 {{ f = $1 }} $3 ~ /s/ {{ s = $1 }} END {{ print (f ? f : s) }}'); \
         [ -n \"$p\" ] && printf '{MARK}%s\\n' \"$(readlink \"/proc/$p/cwd\" 2>/dev/null || \
         lsof -a -p \"$p\" -d cwd -Fn 2>/dev/null | sed -n 's/^n//p')\""
    ))
}

/// The directory [`command`] printed: an absolute path, or nothing.
pub fn parse(output: &str) -> Option<String> {
    output
        .lines()
        .find_map(|line| line.strip_prefix(MARK))
        .map(str::trim_end)
        .filter(|path| path.starts_with('/'))
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_terminal_s_name_is_put_in_the_command() {
        let asked = command("/dev/pts/146").unwrap();
        assert!(asked.contains("ps -t 'pts/146'"), "{asked}");
        assert!(command("ttys001").unwrap().contains("'ttys001'"));
        for refused in ["", "/", "pts/1'; rm -rf ~", "pts/../x", "pts 1", "$(id)"] {
            assert_eq!(command(refused), None, "{refused}");
        }
    }

    #[test]
    fn the_answer_is_the_marked_absolute_path_and_nothing_else() {
        assert_eq!(
            parse("Welcome to the cluster\nTETHER-CWD /cfs/home/a/project\n"),
            Some("/cfs/home/a/project".into())
        );
        assert_eq!(parse("TETHER-CWD \n"), None);
        assert_eq!(parse("TETHER-CWD relative\n"), None);
        assert_eq!(parse("/etc\n"), None);
    }

    /// The command as a shell runs it, on this machine's own terminal.
    #[cfg(unix)]
    #[test]
    fn the_command_answers_for_a_terminal_here() {
        let Ok(tty) = std::process::Command::new("ps")
            .args(["-o", "tty=", "-p", &std::process::id().to_string()])
            .output()
        else {
            return;
        };
        let tty = String::from_utf8_lossy(&tty.stdout).trim().to_owned();
        // A test run with no terminal has none to ask about.
        let Some(asked) = command(&tty).filter(|_| tty != "??" && tty != "?") else { return };
        let output = std::process::Command::new("/bin/sh").args(["-c", &asked]).output().unwrap();
        let found = parse(&String::from_utf8_lossy(&output.stdout));
        assert!(found.is_some_and(|path| path.starts_with('/')));
    }
}
