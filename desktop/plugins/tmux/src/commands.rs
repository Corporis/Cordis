//! Lines the menu runs in the shell.
//!
//! A session id is only ever `$` and digits, and a name is quoted the way
//! tmux quotes one. A control character is refused rather than escaped into
//! the shell.

pub(crate) const REJECTED: &str =
    "Names must be shorter than 1025 bytes and contain no control characters";

pub(crate) fn quote(value: &str) -> Option<String> {
    if value.is_empty()
        || value.len() > 1024
        || value.chars().any(|scalar| (scalar as u32) < 0x20 || scalar == '\u{7f}')
    {
        return None;
    }
    Some(format!("'{}'", value.replace('\'', r"'\''")))
}

pub(crate) fn is_session_id(id: &str) -> bool {
    is_marked(id, '$')
}

pub(crate) fn is_pane_id(id: &str) -> bool {
    is_marked(id, '%')
}

fn is_marked(id: &str, mark: char) -> bool {
    let mut chars = id.chars();
    chars.next() == Some(mark)
        && (2..=20).contains(&id.len())
        && chars.all(|scalar| scalar.is_ascii_digit())
}

/// `'id'`, or nothing when `id` is not a session id.
pub(crate) fn session_target(id: &str) -> Option<String> {
    is_session_id(id).then(|| format!("'{id}'"))
}

/// The line a free shell runs, so tmux draws in this terminal.
/// A name that cannot be quoted falls back to the session id.
pub(crate) fn attach_line(name: &str, id: &str, window: Option<u32>) -> Option<String> {
    let target = quote(name).or_else(|| session_target(id))?;
    let mut line = format!("tmux attach-session -t {target}");
    if let Some(window) = window {
        line.push_str(&format!(" \\; select-window -t @{window}"));
    }
    Some(line)
}

pub(crate) fn switch_client(tty: &str, session: &str) -> Option<String> {
    Some(format!("tmux switch-client -c {} -t {}", quote(tty)?, session_target(session)?))
}

pub(crate) fn select_window(id: u32) -> String {
    format!("tmux select-window -t @{id}")
}

pub(crate) fn new_window(session: &str) -> Option<String> {
    session_target(session).map(|session| format!("tmux new-window -t {session}"))
}

pub(crate) fn split(session: &str, horizontal: bool) -> Option<String> {
    let session = session_target(session)?;
    let flag = if horizontal { "-h" } else { "-v" };
    Some(format!("tmux split-window {flag} -t {session}"))
}

pub(crate) fn zoom(session: &str) -> Option<String> {
    session_target(session).map(|session| format!("tmux resize-pane -Z -t {session}"))
}

/// `flag` is tmux's `-L`, `-D`, `-U` or `-R`.
pub(crate) fn select_pane(session: &str, flag: &str) -> Option<String> {
    session_target(session).map(|session| format!("tmux select-pane {flag} -t {session}"))
}

pub(crate) fn cycle_window(session: &str, forward: bool) -> Option<String> {
    let verb = if forward { "next-window" } else { "previous-window" };
    session_target(session).map(|session| format!("tmux {verb} -t {session}"))
}

pub(crate) fn detach(tty: &str) -> Option<String> {
    quote(tty).map(|tty| format!("tmux detach-client -t {tty}"))
}

pub(crate) fn detach_session(session: &str) -> Option<String> {
    session_target(session).map(|session| format!("tmux detach-client -s {session}"))
}

pub(crate) fn kill_session(session: &str) -> Option<String> {
    session_target(session).map(|session| format!("tmux kill-session -t {session}"))
}

pub(crate) fn kill_window(id: u32) -> String {
    format!("tmux kill-window -t @{id}")
}

pub(crate) fn rename_window(id: u32, name: &str) -> Option<String> {
    quote(name).map(|name| format!("tmux rename-window -t @{id} {name}"))
}

pub(crate) fn rename_session(session: &str, name: &str) -> Option<String> {
    Some(format!("tmux rename-session -t {} {}", session_target(session)?, quote(name)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attach_is_one_line_and_a_name_cannot_become_a_second_command() {
        assert_eq!(attach_line("dev", "$1", None).as_deref(), Some("tmux attach-session -t 'dev'"));
        assert_eq!(
            attach_line("dev", "$1", Some(4)).as_deref(),
            Some("tmux attach-session -t 'dev' \\; select-window -t @4")
        );
        assert_eq!(
            attach_line("it's $(id)", "$1", None).as_deref(),
            Some("tmux attach-session -t 'it'\\''s $(id)'")
        );
        assert_eq!(
            attach_line("bad\nname", "$1", None).as_deref(),
            Some("tmux attach-session -t '$1'")
        );
        assert_eq!(attach_line("bad\nname", "$(id)", None), None);
        assert_eq!(attach_line("", "$2", None).as_deref(), Some("tmux attach-session -t '$2'"));
    }

    #[test]
    fn a_client_that_is_already_tmux_is_switched() {
        assert_eq!(
            switch_client("/dev/ttys001", "$3").as_deref(),
            Some("tmux switch-client -c '/dev/ttys001' -t '$3'")
        );
        assert_eq!(switch_client("/dev/ttys001", "dev"), None);
        assert_eq!(switch_client("bad\ntty", "$1"), None);
        assert_eq!(new_window("$1").as_deref(), Some("tmux new-window -t '$1'"));
        assert_eq!(split("$1", true).as_deref(), Some("tmux split-window -h -t '$1'"));
        assert_eq!(split("$1", false).as_deref(), Some("tmux split-window -v -t '$1'"));
        assert_eq!(zoom("$1").as_deref(), Some("tmux resize-pane -Z -t '$1'"));
        assert_eq!(select_pane("$1", "-L").as_deref(), Some("tmux select-pane -L -t '$1'"));
        assert_eq!(cycle_window("$1", true).as_deref(), Some("tmux next-window -t '$1'"));
        assert_eq!(cycle_window("$1", false).as_deref(), Some("tmux previous-window -t '$1'"));
        assert_eq!(detach("/dev/ttys001").as_deref(), Some("tmux detach-client -t '/dev/ttys001'"));
        assert_eq!(detach_session("$1").as_deref(), Some("tmux detach-client -s '$1'"));
        assert_eq!(kill_session("$1").as_deref(), Some("tmux kill-session -t '$1'"));
        assert_eq!(kill_window(4), "tmux kill-window -t @4");
        assert_eq!(rename_window(2, "edit").as_deref(), Some("tmux rename-window -t @2 'edit'"));
        assert_eq!(rename_window(2, "bad\nname"), None);
        assert_eq!(rename_window(2, ""), None);
    }

    #[test]
    fn a_session_is_renamed_by_its_id_and_a_name_cannot_become_a_second_command() {
        assert_eq!(
            rename_session("$1", "ops").as_deref(),
            Some("tmux rename-session -t '$1' 'ops'")
        );
        assert_eq!(
            rename_session("$1", "it's; rm -rf ~").as_deref(),
            Some("tmux rename-session -t '$1' 'it'\\''s; rm -rf ~'")
        );
        assert_eq!(rename_session("$1", "bad\u{1b}name"), None);
        assert_eq!(rename_session("$1", ""), None);
        assert_eq!(rename_session("dev", "ops"), None);
        assert_eq!(rename_session("$1", &"x".repeat(1025)), None);
    }
}
