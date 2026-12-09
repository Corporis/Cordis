//! What `list-sessions` and `list-windows` say, and a session created once.
//!
//! `|` and not a tab: tmux 3.2 rewrites C0 in `-F` output to `_`, so a
//! tab-separated listing arrives as one field and parses as no sessions.

use cordis_plugin::{BoxFuture, Lease, Output};

use crate::commands::{self, quote};

pub(crate) const LIST_SESSIONS: &str =
    "tmux list-sessions -F '#{session_id}|#{session_attached}|#{session_name}'";
/// Every pane's device, one a line.
pub(crate) const PANE_TTYS: &str = "tmux list-panes -a -F '#{pane_tty}'";
/// Lets a pane's graphics through to this terminal, a hidden pane's too:
/// without it tmux drops Kitty image commands, and a program that draws
/// images — Codex is one — finds `allow-passthrough` short of `all` and
/// shows none. Set on the server, as a running option, never in a file.
pub(crate) const PASS_IMAGES: &str = "tmux set-option -g allow-passthrough all";
pub(crate) const LIST_WINDOWS: &str = "tmux list-windows -a -F '#{session_id}|#{window_id}|#{window_index}|#{window_active}|#{window_panes}|#{window_name}'";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Window {
    pub(crate) id: u32,
    pub(crate) index: u32,
    pub(crate) name: String,
    pub(crate) active: bool,
    pub(crate) panes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Session {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) attached: bool,
    pub(crate) windows: Vec<Window>,
}

pub(crate) enum LoadFail {
    /// The binary is not there. Distinct from a server that has not started.
    Missing(String),
    Failed(String),
}

/// Runs `command` and surfaces a non-zero status as the text a person sees.
pub(crate) async fn capture(lease: &dyn Lease, command: &str) -> Result<String, String> {
    let output = lease.execute(command.to_owned()).await?;
    text_if_ok(command, &output)
}

/// A failure that said nothing is named by its command and how it ended:
/// 255 is `ssh` itself, a lower status tmux, no status a signal.
fn text_if_ok(command: &str, output: &Output) -> Result<String, String> {
    if output.status != Some(0) {
        let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
        let text = Some(said(&output.stderr))
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| said(&output.stdout));
        if !text.is_empty() {
            return Err(text);
        }
        let name = command.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
        let ended = output.status.map_or("killed".to_owned(), |status| format!("exit {status}"));
        return Err(format!("{name}: {ended}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(crate) async fn load(lease: &dyn Lease) -> Result<Vec<Session>, LoadFail> {
    match capture(lease, "tmux -V").await {
        Ok(_) => {}
        Err(error) if missing_binary(&error) => return Err(LoadFail::Missing(error)),
        Err(error) => return Err(LoadFail::Failed(error)),
    }
    let sessions = match capture(lease, LIST_SESSIONS).await {
        Ok(text) => text,
        Err(error) if empty_server(&error) => String::new(),
        Err(error) => return Err(LoadFail::Failed(error)),
    };
    // Windows that cannot be listed are shown as none, not a failed view.
    let windows = capture(lease, LIST_WINDOWS).await.unwrap_or_default();
    assemble(&sessions, &windows).map_err(LoadFail::Failed)
}

fn missing_binary(error: &str) -> bool {
    let text = error.to_ascii_lowercase();
    text.contains("not found") || text.contains("no such file") || text.contains("not installed")
}

fn empty_server(error: &str) -> bool {
    let text = error.to_ascii_lowercase();
    text.contains("no server running") || text.contains("no such file or directory")
}

/// Keeps the order already shown. tmux may return a different order after a
/// rename; only a new row goes at the end. Windows of one session do the same.
pub(crate) fn merge(previous: &[Session], mut listed: Vec<Session>) -> Vec<Session> {
    let mut ordered = Vec::new();
    for previous in previous {
        let Some(index) = listed.iter().position(|session| session.id == previous.id) else {
            continue;
        };
        let mut updated = listed.remove(index);
        let mut windows = std::mem::take(&mut updated.windows);
        let mut retained = Vec::new();
        for window in &previous.windows {
            if let Some(index) = windows.iter().position(|candidate| candidate.id == window.id) {
                retained.push(windows.remove(index));
            }
        }
        retained.extend(windows);
        updated.windows = retained;
        ordered.push(updated);
    }
    ordered.extend(listed);
    ordered
}

pub(crate) fn assemble(sessions: &str, windows: &str) -> Result<Vec<Session>, String> {
    let mut by_session: Vec<(String, Vec<Window>)> = Vec::new();
    for line in windows.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if let Some((session, window)) = parse_window(line) {
            if let Some((_, list)) = by_session.iter_mut().find(|(id, _)| id == &session) {
                list.push(window);
            } else {
                by_session.push((session, vec![window]));
            }
        }
    }
    let mut listed = Vec::new();
    for line in sessions.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let Some((id, name, attached)) = parse_session(line) else { continue };
        let windows = by_session
            .iter()
            .find(|(session, _)| session == &id)
            .map(|(_, windows)| windows.clone())
            .unwrap_or_default();
        listed.push(Session { id, name, attached, windows });
    }
    if listed.is_empty() && sessions.lines().any(|line| !line.trim().is_empty()) {
        let sample = sessions.lines().find(|line| !line.trim().is_empty()).unwrap_or("");
        return Err(format!("Invalid tmux session metadata: {sample}"));
    }
    Ok(listed)
}

/// A named session, optionally starting in the shell’s current directory.
pub(crate) fn new_session_command(name: &str, directory: Option<&str>) -> Result<String, String> {
    let mut command = String::from("tmux new-session -d -P -F '#{session_id}|#{session_name}'");
    if let Some(directory) = directory {
        let quoted = quote(directory).ok_or_else(|| commands::REJECTED.to_owned())?;
        command.push_str(" -c ");
        command.push_str(&quoted);
    }
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a session name.".into());
    }
    let quoted = quote(name).ok_or_else(|| commands::REJECTED.to_owned())?;
    command.push_str(" -s ");
    command.push_str(&quoted);
    Ok(command)
}

pub(crate) fn parse_created(text: &str) -> Option<(String, String)> {
    for line in text.lines() {
        let line = line.trim().trim_end_matches('\r');
        let Some((id, name)) = line.split_once('|') else { continue };
        let id = id.trim();
        let name = name.trim();
        if !commands::is_session_id(id) || name.is_empty() {
            continue;
        }
        return Some((id.to_owned(), name.to_owned()));
    }
    None
}

/// A creation that attached badly is kept, so a retry does not make a second one.
#[derive(Default)]
pub(crate) struct Creation {
    pending: Option<(String, Session)>,
}

impl Creation {
    pub(crate) async fn perform(
        &mut self,
        name: &str,
        mut create: impl FnMut(String) -> BoxFuture<Result<Session, String>>,
        mut attach: impl FnMut(Session) -> BoxFuture<Result<(), String>>,
    ) -> Result<Session, String> {
        let session = if let Some((pending, session)) = &self.pending
            && pending == name
        {
            session.clone()
        } else {
            let session = create(name.to_owned()).await?;
            self.pending = Some((name.to_owned(), session.clone()));
            session
        };
        attach(session.clone()).await?;
        self.pending = None;
        Ok(session)
    }
}

fn parse_session(line: &str) -> Option<(String, String, bool)> {
    let parts = fields(line, 3)?;
    if !commands::is_session_id(parts[0]) {
        return None;
    }
    Some((parts[0].to_owned(), parts[2].to_owned(), parts[1] != "0"))
}

fn parse_window(line: &str) -> Option<(String, Window)> {
    let parts = fields(line, 6)?;
    if !commands::is_session_id(parts[0]) {
        return None;
    }
    Some((
        parts[0].to_owned(),
        Window {
            id: number(parts[1])?,
            index: number(parts[2])?,
            name: parts[5].to_owned(),
            active: parts[3] == "1",
            panes: number(parts[4])?,
        },
    ))
}

fn number(value: &str) -> Option<u32> {
    value.trim_start_matches(['%', '@', '$']).parse().ok()
}

/// `|` is what we ask for. A tab is accepted so a build that still emits one
/// is not a second parser. `splitn` leaves a delimiter inside the name.
fn fields(line: &str, count: usize) -> Option<Vec<&str>> {
    for delimiter in ['|', '\t'] {
        if line.bytes().filter(|byte| *byte == delimiter as u8).count() + 1 >= count {
            let parts: Vec<&str> = line.splitn(count, delimiter).collect();
            if parts.len() == count {
                return Some(parts);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, name: &str, windows: Vec<Window>) -> Session {
        Session { id: id.into(), name: name.into(), attached: false, windows }
    }

    fn window(id: u32, name: &str) -> Window {
        Window { id, index: id, name: name.into(), active: false, panes: 1 }
    }

    #[test]
    fn sessions_carry_windows_and_a_banner_line_is_skipped() {
        let sessions = "$1|1|molpy-molrs\n$2|0|molpack\nnoise\n";
        let windows = "$1|@12|1|1|1|claude\n$2|@4|0|0|1|zsh\n$2|@5|1|1|2|vim\n";
        let listed = assemble(sessions, windows).unwrap();
        assert_eq!(listed[0].id, "$1");
        assert_eq!(listed[0].name, "molpy-molrs");
        assert!(listed[0].attached);
        assert_eq!(listed[0].windows[0].id, 12);
        assert_eq!(listed[1].windows.len(), 2);
        assert_eq!(listed[1].windows[1].name, "vim");
    }

    #[test]
    fn a_tab_separated_listing_still_parses_and_a_name_may_contain_the_mark() {
        let listed = assemble("$1\t0\tmol|pack\n", "").unwrap();
        assert_eq!(listed[0].name, "mol|pack");
        assert!(assemble("not a session\n", "").is_err());
        assert!(assemble("", "garbage").unwrap().is_empty());
    }

    #[test]
    fn a_refresh_keeps_the_order_already_shown() {
        let previous =
            vec![session("$2", "ops", vec![window(5, "old")]), session("$1", "dev", vec![])];
        let listed = vec![
            session("$1", "dev", vec![window(1, "a")]),
            session("$3", "new", vec![]),
            session("$2", "renamed", vec![window(9, "late"), window(5, "kept")]),
        ];
        let merged = merge(&previous, listed);
        assert_eq!(
            merged.iter().map(|session| session.id.as_str()).collect::<Vec<_>>(),
            ["$2", "$1", "$3"]
        );
        assert_eq!(merged[0].name, "renamed");
        assert_eq!(merged[0].windows.iter().map(|window| window.id).collect::<Vec<_>>(), [5, 9]);
    }

    #[test]
    fn a_silent_failure_names_the_command_and_how_it_ended() {
        let output = |status, stdout: &[u8], stderr: &[u8]| Output {
            status,
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
        };
        let switch = "tmux switch-client -c '/dev/pts/1' -t '$2'";
        assert_eq!(
            text_if_ok(switch, &output(Some(1), b"", b"")),
            Err("tmux switch-client: exit 1".into())
        );
        assert_eq!(
            text_if_ok(switch, &output(Some(255), b"", b" \n")),
            Err("tmux switch-client: exit 255".into())
        );
        assert_eq!(
            text_if_ok(switch, &output(None, b"", b"")),
            Err("tmux switch-client: killed".into())
        );
        assert_eq!(
            text_if_ok(switch, &output(Some(1), b"", b"no session\n")),
            Err("no session".into())
        );
        assert_eq!(text_if_ok(switch, &output(Some(0), b"ok", b"")), Ok("ok".into()));
    }

    #[test]
    fn creation_requires_a_name_and_an_attach_retry_reuses_the_session() {
        assert!(new_session_command("  ", Some("/work")).is_err());
        assert_eq!(
            new_session_command("dev", None).as_deref(),
            Ok("tmux new-session -d -P -F '#{session_id}|#{session_name}' -s 'dev'")
        );
        assert!(new_session_command("bad\nname", None).is_err());
        assert_eq!(parse_created("banner\n$4|dev\n").unwrap(), ("$4".into(), "dev".into()));
        assert!(parse_created("no session here").is_none());

        let created = session("$4", "dev", vec![]);
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut creation = Creation::default();
        let fail = {
            let calls = std::sync::Arc::clone(&calls);
            let created = created.clone();
            move |_| {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let created = created.clone();
                Box::pin(async move { Ok(created) }) as BoxFuture<_>
            }
        };
        let error = cordis_plugin::testing::block_on(
            creation.perform("dev", fail, |_| Box::pin(async { Err("attach".into()) })),
        );
        assert!(error.is_err());
        let again = cordis_plugin::testing::block_on(creation.perform(
            "dev",
            |_| Box::pin(async { panic!("created twice") }),
            |_| Box::pin(async { Ok(()) }),
        ));
        assert_eq!(again.unwrap().id, "$4");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
