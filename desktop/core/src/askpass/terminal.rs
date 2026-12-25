//! The relay for an `ssh` typed in a terminal here. It asks the running app
//! first, as a login of its own does; what the app cannot answer is asked
//! where `ssh` would have asked it, in the terminal. So a terminal whose app
//! has gone, or a question about a host nobody saved, reads as it always did.

use std::fs::File;
use std::io::{Error, Read, Result, Write};
use std::os::fd::AsRawFd;

use super::{Question, Request, Response, relay};

/// The socket a terminal's `ssh` asks at. Its own name: [`super::SOCKET`]
/// in a person's shell would make Cordis started there a relay.
pub const SOCKET: &str = "CORDIS_TERMINAL_ASKPASS";
/// The token its questions carry. It opens nothing: who asks is read from
/// the system (`terminal_ssh`).
pub const TOKEN: &str = "terminal";

/// What a control-C types.
const INTERRUPT: u8 = 3;

pub(super) fn run(socket: &std::path::Path) -> i32 {
    let prompt = std::env::args().nth(1).unwrap_or_default();
    let kind = std::env::var("SSH_ASKPASS_PROMPT").unwrap_or_default();
    match answer(socket, prompt, &kind) {
        Ok(Some(answer)) => {
            println!("{answer}");
            0
        }
        Ok(None) => 1,
        Err(error) => {
            eprintln!("cordis askpass: {error}");
            1
        }
    }
}

fn answer(socket: &std::path::Path, prompt: String, kind: &str) -> Result<Option<String>> {
    if kind == "none" {
        // A notice, such as a security key to touch: `ssh` ends this
        // process once it has been.
        writeln!(terminal()?, "{}", shown(&prompt))?;
        loop {
            std::thread::park();
        }
    }
    let confirm = kind == "confirm";
    let request = Request { token: TOKEN.into(), prompt, confirm };
    // No app to ask, or not this one: the terminal is asked instead.
    let Response { answer, note } = relay(socket, &request).unwrap_or_default();
    if let Some(note) = note
        && let Ok(mut terminal) = terminal()
    {
        writeln!(terminal, "{}", shown(&note))?;
    }
    if answer.is_some() {
        return Ok(answer);
    }
    let quiet = std::env::var("GIT_TERMINAL_PROMPT").is_ok_and(|asks| asks == "0");
    if quiet && from_git(&request.prompt) {
        return Ok(None);
    }
    let typed = ask(&terminal()?, &request.prompt, confirm || echoes(&request.prompt))?;
    if confirm {
        return Ok(typed.eq_ignore_ascii_case("yes").then(String::new));
    }
    Ok(Some(typed))
}

fn terminal() -> Result<File> {
    File::options().read(true).write(true).open("/dev/tty")
}

/// Whether `git` asks, for an address it reaches without `ssh`: it runs an
/// askpass even where `GIT_TERMINAL_PROMPT=0` says to ask nobody.
fn from_git(prompt: &str) -> bool {
    ["Username for '", "Password for '"].iter().any(|asks| prompt.starts_with(asks))
}

/// Whether what is typed may be seen: a host key's yes or no, and the user
/// name `git` asks for, which are no secret. A server's own wish is not
/// passed on by `ssh`, so its questions are hidden.
fn echoes(prompt: &str) -> bool {
    Question::of(prompt) == Question::HostKey
        || prompt.starts_with("Please type 'yes'")
        || prompt.starts_with("Username for ")
}

/// A prompt as it may be written to a terminal: no escape sequences.
fn shown(text: &str) -> String {
    text.chars().filter(|c| *c == '\n' || !c.is_control()).collect()
}

/// Writes `prompt` and reads a line, unseen unless `echo`. The terminal is
/// put back as it was however that ends: a control-C is read here rather
/// than left to end this process halfway, then given to everything in front.
fn ask(mut terminal: &File, prompt: &str, echo: bool) -> Result<String> {
    let before = settings(terminal)?;
    let mut reading = before;
    reading.c_lflag |= libc::ICANON;
    reading.c_lflag &= !libc::ISIG;
    reading.c_cc[libc::VEOL] = INTERRUPT;
    if echo {
        reading.c_lflag |= libc::ECHO;
    } else {
        reading.c_lflag &= !(libc::ECHO | libc::ECHONL);
    }
    // Before the prompt: what is typed the moment it shows is unseen too.
    set(terminal, &reading)?;
    let line = terminal.write_all(shown(prompt).as_bytes()).and_then(|()| read_line(terminal));
    set(terminal, &before)?;
    let line = line?;
    if !echo || line.last() == Some(&INTERRUPT) {
        terminal.write_all(b"\n")?;
    }
    if line.last() == Some(&INTERRUPT) {
        // Not to itself: a sender that dies of it first leaves the rest of
        // its group, `ssh` with it, without the signal on macOS.
        // SAFETY: a signal's disposition, and this process's own group.
        unsafe {
            libc::signal(libc::SIGINT, libc::SIG_IGN);
            libc::kill(0, libc::SIGINT);
        }
        return Err(Error::from(std::io::ErrorKind::Interrupted));
    }
    String::from_utf8(line).map_err(Error::other)
}

/// One line without its end; an [`INTERRUPT`] ends one and is kept. The
/// terminal closing, or a control-D at its start, is an error: not an
/// empty answer.
fn read_line(mut from: impl Read) -> Result<Vec<u8>> {
    let mut line = Vec::new();
    let mut byte = [0u8];
    loop {
        if from.read(&mut byte)? == 0 {
            return Err(Error::from(std::io::ErrorKind::UnexpectedEof));
        }
        match byte[0] {
            b'\n' | b'\r' => return Ok(line),
            INTERRUPT => {
                line.push(INTERRUPT);
                return Ok(line);
            }
            other => line.push(other),
        }
    }
}

fn settings(terminal: &File) -> Result<libc::termios> {
    let mut settings = std::mem::MaybeUninit::<libc::termios>::zeroed();
    // SAFETY: an open descriptor, and a buffer of the type it fills.
    if unsafe { libc::tcgetattr(terminal.as_raw_fd(), settings.as_mut_ptr()) } != 0 {
        return Err(Error::last_os_error());
    }
    // SAFETY: the call succeeded, so the struct is filled.
    Ok(unsafe { settings.assume_init() })
}

fn set(terminal: &File, settings: &libc::termios) -> Result<()> {
    // SAFETY: an open descriptor and settings read from it.
    match unsafe { libc::tcsetattr(terminal.as_raw_fd(), libc::TCSADRAIN, settings) } {
        0 => Ok(()),
        _ => Err(Error::last_os_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_no_secret_is_seen_as_typed() {
        assert!(echoes("Are you sure you want to continue connecting (yes/no/[fingerprint])? "));
        assert!(echoes("Please type 'yes', 'no' or the fingerprint: "));
        assert!(echoes("Username for 'https://example.org': "));
        for secret in ["ada@lab's password: ", "(ada@lab) Verification code: ", "PIN: "] {
            assert!(!echoes(secret), "{secret}");
        }
    }

    #[test]
    fn git_s_own_questions_are_told_from_ssh_s() {
        assert!(from_git("Username for 'https://example.org': "));
        assert!(from_git("Password for 'https://ada@example.org': "));
        assert!(!from_git("ada@lab's password: "));
        assert!(!from_git("(ada@lab) Password: "));
    }

    #[test]
    fn a_prompt_cannot_steer_the_terminal() {
        assert_eq!(shown("a\u{1b}[2Jb\r\u{7}\nc"), "a[2Jb\nc");
    }

    #[test]
    fn a_line_ends_at_return_or_control_c_and_not_at_the_end_of_input() {
        assert_eq!(read_line(&b"code\nmore"[..]).unwrap(), b"code");
        assert_eq!(read_line(&b"\n"[..]).unwrap(), b"");
        assert_eq!(read_line(&b"co\x03"[..]).unwrap(), b"co\x03");
        assert!(read_line(&b"co"[..]).is_err());
    }
}
