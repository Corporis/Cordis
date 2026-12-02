//! Where a wheel over a tmux client goes.
//!
//! The pane id is the only part of a scroll command that changes, and it is
//! only ever `%` and digits. The status line and the borders are not a pane:
//! scrolling them is how a window changes under the pointer.

use std::time::Duration;

use tether_plugin::LinkLocation;

use crate::commands;

pub(crate) const PANE_TTL: Duration = Duration::from_millis(300);
/// How long which session a terminal is a client of is trusted for the
/// wheel. The host's watch keeps it this fresh only while a panel is shown;
/// past it, the wheel holds its notches and asks.
pub(crate) const CLIENT_FRESH: Duration = Duration::from_secs(10);
const REPEAT_CAP: i32 = 500;
const FORMAT: &str = "#{pane_id}|#{pane_left}|#{pane_top}|#{pane_width}|#{pane_height}|#{alternate_on}|#{mouse_any_flag}|#{pane_in_mode}|#{pane_active}|#{window_zoomed_flag}|#{window_height}|#{status-position}|#{status}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) lines: i32,
    pub(crate) column: u16,
    pub(crate) row: u16,
}

impl Held {
    pub(crate) const fn empty() -> Self {
        Self { lines: 0, column: 0, row: 0 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Notches {
    lines: i32,
    column: u16,
    row: u16,
}

impl Notches {
    pub(crate) fn lines(&self) -> i32 {
        self.lines
    }

    pub(crate) fn add(&mut self, lines: i32, column: u16, row: u16) {
        if lines == 0 {
            return;
        }
        self.lines = self.lines.saturating_add(lines);
        self.column = column;
        self.row = row;
    }

    pub(crate) fn take(&mut self) -> Held {
        let held = Held { lines: self.lines, column: self.column, row: self.row };
        *self = Self::default();
        held
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Scroll {
    pub(crate) text: String,
    pub(crate) applied: i32,
}

pub(crate) fn scroll_command(target: &str, lines: i32) -> Option<Scroll> {
    if lines == 0 || !commands::is_pane_id(target) {
        return None;
    }
    let magnitude = lines.unsigned_abs().min(REPEAT_CAP as u32);
    if magnitude == 0 {
        return None;
    }
    let applied = if lines > 0 { magnitude as i32 } else { -(magnitude as i32) };
    let quoted = format!("'{target}'");
    let text = if lines > 0 {
        format!(
            "tmux copy-mode -e -t {quoted} \\; send-keys -X -N {magnitude} -t {quoted} scroll-up"
        )
    } else {
        format!("tmux send-keys -X -N {magnitude} -t {quoted} scroll-down")
    };
    Some(Scroll { text, applied })
}

pub(crate) fn cancel(pane: &str) -> Option<String> {
    commands::is_pane_id(pane).then(|| format!("tmux send-keys -X -t '{pane}' cancel"))
}

pub(crate) fn claims(
    connected: bool,
    session: Option<&str>,
    tty: Option<&str>,
    known: Option<&str>,
) -> bool {
    match (connected, session, tty, known) {
        (true, Some(session), Some(tty), Some(known)) => {
            tty == known && commands::is_session_id(session)
        }
        _ => false,
    }
}

/// A lookup still in flight for a tty we have not settled. A tty already
/// known not to be a client is not held, even mid-refresh.
pub(crate) fn holds(
    connected: bool,
    tty: Option<&str>,
    known: Option<&str>,
    session: Option<&str>,
    lookup: bool,
) -> bool {
    let Some(tty) = tty else { return false };
    if !connected || !lookup {
        return false;
    }
    if session.is_none() && known == Some(tty) {
        return false;
    }
    true
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pane {
    pub(crate) id: String,
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) alternate: bool,
    pub(crate) wants_mouse: bool,
    pub(crate) in_mode: bool,
    pub(crate) active: bool,
    pub(crate) zoomed: bool,
    pub(crate) window_height: i32,
    pub(crate) status_lines: i32,
    pub(crate) status_top: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Report,
    Scroll(String),
    Stop,
    Ignore,
}

pub(crate) fn list_command(session: &str) -> Option<String> {
    commands::is_session_id(session)
        .then(|| format!("tmux list-panes -t '{session}' -F '{FORMAT}'"))
}

pub(crate) fn parse(text: &str) -> Option<Vec<Pane>> {
    let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    if lines.is_empty() {
        return None;
    }
    lines.into_iter().map(parse_line).collect()
}

pub(crate) fn decide(panes: &[Pane], column: i32, row: i32) -> Target {
    if panes.is_empty() || column < 0 || row < 0 {
        return Target::Report;
    }
    let Some(pane) = pane_at(panes, column, row) else { return Target::Ignore };
    if pane.in_mode {
        return Target::Scroll(pane.id);
    }
    if pane.wants_mouse {
        return Target::Report;
    }
    if pane.alternate {
        return Target::Stop;
    }
    Target::Scroll(pane.id)
}

pub(crate) fn pane_at(panes: &[Pane], column: i32, row: i32) -> Option<Pane> {
    if column < 0 || row < 0 {
        return None;
    }
    let sample = panes.first()?;
    if sample.status_top {
        if row < sample.status_lines {
            return None;
        }
    } else if sample.status_lines > 0 && row >= sample.window_height {
        return None;
    }
    let pane_row = row - if sample.status_top { sample.status_lines } else { 0 };
    panes
        .iter()
        .filter(|pane| !pane.zoomed || pane.active)
        .find(|pane| hit(pane, column, pane_row))
        .cloned()
}

fn hit(pane: &Pane, column: i32, row: i32) -> bool {
    column >= pane.left
        && column < pane.left + pane.width
        && row >= pane.top
        && row < pane.top + pane.height
}

fn parse_line(line: &str) -> Option<Pane> {
    let parts: Vec<&str> = line.split('|').collect();
    if parts.len() != 13 || !commands::is_pane_id(parts[0]) {
        return None;
    }
    Some(Pane {
        id: parts[0].to_owned(),
        left: coordinate(parts[1])?,
        top: coordinate(parts[2])?,
        width: dimension(parts[3])?,
        height: dimension(parts[4])?,
        alternate: flag(parts[5])?,
        wants_mouse: flag(parts[6])?,
        in_mode: flag(parts[7])?,
        active: flag(parts[8])?,
        zoomed: flag(parts[9])?,
        window_height: dimension(parts[10])?,
        status_top: status_position(parts[11])?,
        status_lines: status_count(parts[12])?,
    })
}

fn coordinate(text: &str) -> Option<i32> {
    let value: i32 = text.parse().ok()?;
    (0..10_000).contains(&value).then_some(value)
}

fn dimension(text: &str) -> Option<i32> {
    let value: i32 = text.parse().ok()?;
    (1..=10_000).contains(&value).then_some(value)
}

fn flag(text: &str) -> Option<bool> {
    match text {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

fn status_position(text: &str) -> Option<bool> {
    match text {
        "top" => Some(true),
        "bottom" => Some(false),
        _ => None,
    }
}

fn status_count(text: &str) -> Option<i32> {
    match text {
        "off" => Some(0),
        "on" => Some(1),
        _ => {
            let value: i32 = text.parse().ok()?;
            (0..=5).contains(&value).then_some(value)
        }
    }
}

/// A directory travels in the last field, so a path may contain spaces and `|`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Directory {
    pub(crate) pane: Pane,
    pub(crate) directory: String,
}

pub(crate) fn directories_command(session: &str) -> Option<String> {
    commands::is_session_id(session)
        .then(|| format!("tmux list-panes -t '{session}' -F '{FORMAT}|#{{pane_current_path}}'"))
}

pub(crate) fn parse_directories(text: &str) -> Option<Vec<Directory>> {
    let mut entries = Vec::new();
    for line in text.split('\n') {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.splitn(14, '|').collect();
        if fields.len() != 14
            || !fields[13].starts_with('/')
            || fields[13].contains(char::is_control)
        {
            return None;
        }
        let pane = parse_line(&fields[..13].join("|"))?;
        entries.push(Directory { pane, directory: fields[13].to_owned() });
    }
    if entries.is_empty() { None } else { Some(entries) }
}

pub(crate) struct Found<'a> {
    pub(crate) entry: &'a Directory,
    pub(crate) row: i32,
}

pub(crate) fn cell<'a>(entries: &'a [Directory], at: &LinkLocation) -> Option<Found<'a>> {
    let (column, row) = (i32::from(at.column), i32::from(at.row));
    let panes: Vec<Pane> = entries.iter().map(|entry| entry.pane.clone()).collect();
    let pane = pane_at(&panes, column, row)?;
    let entry = entries.iter().find(|entry| entry.pane.id == pane.id)?;
    let status = if pane.status_top { pane.status_lines } else { 0 };
    Some(Found { entry, row: row - status - pane.top })
}

pub(crate) fn capture_line(pane: &str, row: i32) -> Option<String> {
    if !commands::is_pane_id(pane) || row < 0 {
        return None;
    }
    Some(format!("tmux capture-pane -p -t '{pane}' -S {row} -E {row}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panes(
        alternate: bool,
        wants_mouse: bool,
        in_mode: bool,
        status_top: bool,
        zoomed: bool,
    ) -> Vec<Pane> {
        vec![
            Pane {
                id: "%0".into(),
                left: 0,
                top: 0,
                width: 80,
                height: 10,
                alternate,
                wants_mouse,
                in_mode,
                active: !zoomed,
                zoomed,
                window_height: 19,
                status_lines: 1,
                status_top,
            },
            Pane {
                id: "%1".into(),
                left: 0,
                top: if zoomed { 0 } else { 11 },
                width: 80,
                height: if zoomed { 19 } else { 8 },
                alternate: false,
                wants_mouse: false,
                in_mode: false,
                active: true,
                zoomed,
                window_height: 19,
                status_lines: 1,
                status_top,
            },
        ]
    }

    #[test]
    fn the_wheel_asks_that_pane_to_scroll_and_only_a_pane_id_is_quoted() {
        assert_eq!(
            scroll_command("%2", 4),
            Some(Scroll {
                text: "tmux copy-mode -e -t '%2' \\; send-keys -X -N 4 -t '%2' scroll-up".into(),
                applied: 4,
            })
        );
        assert_eq!(
            scroll_command("%12", -2),
            Some(Scroll {
                text: "tmux send-keys -X -N 2 -t '%12' scroll-down".into(),
                applied: -2
            })
        );
        assert_eq!(scroll_command("%2", 0), None);
        assert_eq!(scroll_command("$1", 4), None);
        assert_eq!(scroll_command("dev", 3), None);
        assert_eq!(scroll_command("%", 3), None);
        assert_eq!(scroll_command("$(id)", 3), None);
        assert_eq!(scroll_command("%1;id", 3), None);
        assert_eq!(scroll_command("%2", 900).unwrap().applied, 500);
        assert!(scroll_command("%2", 900).unwrap().text.contains("-N 500"));
        assert_eq!(cancel("%2").as_deref(), Some("tmux send-keys -X -t '%2' cancel"));
        assert_eq!(cancel("$0"), None);
        assert_eq!(cancel("dev"), None);
    }

    #[test]
    fn a_pane_that_asked_for_the_mouse_keeps_the_wheel() {
        assert_eq!(decide(&panes(false, true, false, false, false), 1, 1), Target::Report);
        assert_eq!(decide(&panes(true, true, false, false, false), 1, 1), Target::Report);
        assert_eq!(decide(&panes(true, false, false, false, false), 1, 1), Target::Stop);
        assert_eq!(
            decide(&panes(true, false, true, false, false), 1, 1),
            Target::Scroll("%0".into())
        );
    }

    #[test]
    fn the_layout_command_quotes_only_a_session_id() {
        assert!(list_command("$1").unwrap().starts_with("tmux list-panes -t '$1' -F "));
        assert_eq!(list_command("dev"), None);
        let line = "%0|0|0|80|10|0|0|0|1|0|19|bottom|on";
        let parsed = parse(line).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, "%0");
        assert_eq!(parsed[0].status_lines, 1);
        assert!(!parsed[0].status_top);
        assert!(parse("%0|0|0|80|10|0|0|0|1|0|19|bottom|on\nbad").is_none());
        assert!(parse("").is_none());
        assert_eq!(decide(&parsed, 0, 3), Target::Scroll("%0".into()));
    }

    #[test]
    fn a_link_uses_the_pointed_pane_even_when_another_pane_is_active() {
        let text = "\
%0|0|0|80|9|0|0|0|0|0|19|top|on|/srv/first | project
%1|0|10|80|9|0|0|0|1|0|19|top|on|/srv/second
";
        let entries = parse_directories(text).unwrap();
        let link = |row| LinkLocation {
            row,
            column: 2,
            fragment: "out.csv".into(),
            alternate_screen: true,
        };
        assert_eq!(cell(&entries, &link(2)).unwrap().entry.directory, "/srv/first | project");
        assert_eq!(cell(&entries, &link(12)).unwrap().entry.directory, "/srv/second");
        assert!(cell(&entries, &link(0)).is_none());
        assert!(cell(&entries, &link(10)).is_none());
        assert!(parse_directories("bad").is_none());
        assert!(parse_directories("").is_none());
        assert!(directories_command("$2").unwrap().contains("#{pane_current_path}"));
        assert_eq!(directories_command("$2'; touch /tmp/unsafe"), None);
    }

    #[test]
    fn a_link_is_matched_to_the_pane_row_that_shows_it() {
        let entries = parse_directories(
            "\
%0|0|0|80|9|0|0|0|0|0|19|top|on|/srv/first
%1|0|10|80|9|0|0|0|1|0|19|top|on|/srv/second
",
        )
        .unwrap();
        let link = |row| LinkLocation {
            row,
            column: 4,
            fragment: "results/ru".into(),
            alternate_screen: true,
        };
        let found = cell(&entries, &link(12)).unwrap();
        assert_eq!(found.entry.directory, "/srv/second");
        assert_eq!(found.row, 1);
        assert!(cell(&entries, &link(0)).is_none());
        assert_eq!(
            capture_line("%1", 1).as_deref(),
            Some("tmux capture-pane -p -t '%1' -S 1 -E 1")
        );
        assert_eq!(capture_line("%1'; touch /tmp/unsafe", 1), None);
        assert_eq!(capture_line("%1", -1), None);
    }

    #[test]
    fn a_settled_client_is_claimed_and_an_unknown_tty_is_held() {
        assert!(claims(true, Some("$1"), Some("ttys001"), Some("ttys001")));
        assert!(!claims(true, Some("dev"), Some("ttys001"), Some("ttys001")));
        assert!(!claims(true, Some("$1"), Some("ttys001"), Some("ttys002")));
        assert!(holds(true, Some("ttys001"), None, None, true));
        assert!(!holds(true, Some("ttys001"), Some("ttys001"), None, true));
        assert!(!holds(false, Some("ttys001"), None, None, true));
    }
}
