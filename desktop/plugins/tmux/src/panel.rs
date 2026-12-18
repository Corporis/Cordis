//! The inspector panel, the tab's mark, and the command catalog.

use cordis_plugin::ui::{Empty, Item, TextStyle, Tone};
use cordis_plugin::{Chord, Command, Mark, Offer, Panel};

use crate::SYMBOL;
use crate::sessions::{self, Session};
use crate::state::{Core, State};

impl Core {
    pub(crate) fn mark(&self) -> Option<Mark> {
        let state = self.lock();
        let id = state.shell_session.clone()?;
        let title = if state.shell_name.is_empty() { id } else { state.shell_name.clone() };
        Some(Mark { symbol: SYMBOL.into(), title })
    }

    pub(crate) fn offers(&self) -> Vec<Offer> {
        let listed = self.listed();
        let attached = self.shell_session().is_some();
        let mut offers = Vec::new();
        if attached {
            offers.extend(
                catalog()
                    .into_iter()
                    .filter(|command| !command.id.starts_with("session"))
                    .map(|command| Offer { id: command.id, title: command.title }),
            );
        }
        for (index, session) in listed.iter().take(4).enumerate() {
            offers.push(Offer { id: format!("session{}", index + 1), title: session.name.clone() });
        }
        offers
    }

    pub(crate) fn panel(&self) -> Panel {
        self.panel_for(cfg!(target_os = "ios"))
    }

    fn panel_for(&self, phone: bool) -> Panel {
        let listed = self.listed();
        let state = self.lock();
        let mut toolbar = toolbar(&state);
        let mut rows = Vec::new();
        if state.lease.is_some() || !listed.is_empty() {
            let refresh = if state.busy {
                Item::Busy
            } else {
                Item::button("refresh-tab", "arrow.clockwise", "Refresh tab")
            };
            let mut shell = shell_row(state.shell_session.is_none());
            if phone {
                rows.push(vec![Item::Header(self.host_label.clone())]);
                shell[0] = press("Original shell", "shell");
                shell.insert(0, lead("terminal"));
                shell.push(Item::Spacer);
                shell.push(Item::button("new-shell", "plus", "New shell"));
            } else {
                rows.push(header(&self.host_label, [refresh], "new-shell", "New shell"));
            }
            rows.push(shell);
            rows.push(vec![Item::Divider]);
        }
        if phone {
            let mut section = vec![Item::Header("Sessions".into()), Item::Spacer];
            section.append(&mut toolbar);
            rows.push(section);
        } else {
            rows.push(header("tmux sessions", toolbar.drain(..), "new", "New session"));
        }
        if let Some((id, initial)) = &state.editing
            && id == "new"
        {
            rows.push(vec![Item::Edit { id: id.clone(), initial: initial.clone() }]);
        }
        // A tree: each session, and under an expanded one its windows.
        for session in &listed {
            let expanded = state.expanded.contains(&session.id);
            let active = state.shell_session.as_deref() == Some(session.id.as_str());
            rows.push(session_row(session, active, expanded, phone));
            if expanded {
                rows.extend(
                    session
                        .windows
                        .iter()
                        .map(|window| window_row(&session.id, window, phone, active)),
                );
            }
        }
        if let Some((id, initial)) = &state.editing
            && let Some(row) = rows.iter_mut().find(|row| {
                row.iter().find(|item| matches!(item, Item::Text { .. })).is_some_and(
                    |item| matches!(item, Item::Text { press: Some(target), .. } if target == id),
                )
            })
        {
            *row = vec![Item::Edit { id: id.clone(), initial: initial.clone() }];
        }
        if phone && !matches!(&state.editing,Some((id,_)) if id=="new") {
            rows.push(vec![Item::button("new", "plus", "New Session")]);
        }
        Panel {
            toolbar,
            rows,
            empty: Some(Empty { title: "tmux sessions".into(), symbol: SYMBOL.into() }),
        }
    }
}

/// Keep section actions beside their title, with the add button last.
fn header(
    title: &str,
    controls: impl IntoIterator<Item = Item>,
    add: &str,
    help: &str,
) -> Vec<Item> {
    let title = if title.trim().is_empty() { "Shell" } else { title };
    let mut row = vec![Item::Header(title.into()), Item::Spacer];
    row.extend(controls);
    row.push(Item::button(add, "plus", help));
    row
}

fn toolbar(state: &State) -> Vec<Item> {
    let mut toolbar = Vec::new();
    let problem = if state.missing { Some("tmux not found") } else { state.error.as_deref() };
    if let Some(problem) = problem {
        toolbar.push(Item::Symbol {
            name: "exclamationmark.triangle".into(),
            tone: Tone::Warning,
            help: Some(problem.into()),
        });
    }
    if state.missing {
        toolbar.push(Item::button("locate", "magnifyingglass", "Locate tmux"));
    }
    toolbar.push(if state.busy {
        Item::Busy
    } else {
        Item::button("refresh", "arrow.clockwise", "Refresh")
    });
    toolbar
}

/// The tab's own shell.
fn shell_row(current: bool) -> Vec<Item> {
    let mut row = vec![press("Shell", "shell")];
    if current {
        row.push(current_mark());
    }
    row
}

/// The row switches to the session, as on the Mac; its chevron shows the
/// windows under it, and hides them again. The session this shell shows
/// also opens a window, as tmux's own `new-window` does.
fn session_row(session: &Session, current: bool, expanded: bool, phone: bool) -> Vec<Item> {
    let mut row = vec![press(&session.name, &format!("session:{}", session.id))];
    let active = session.windows.iter().find(|w| w.active);
    if phone {
        row.insert(0, lead(SYMBOL));
        let count = session.windows.len();
        let mut detail = format!("{count} window{}", if count == 1 { "" } else { "s" });
        if let Some(window) = active.or(session.windows.first()) {
            detail.push_str(&format!("  ·  {}:{}", window.index, window.name));
        }
        row.push(Item::text(detail, TextStyle::Subtle));
    } else if session.windows.len() == 1 {
        row.push(Item::text(&session.windows[0].name, TextStyle::Subtle));
    } else if session.windows.len() > 1 && !expanded {
        row.push(Item::text(session.windows.len().to_string(), TextStyle::Subtle));
    }
    if current && !(phone && expanded && active.is_some()) {
        row.push(current_mark());
    }
    row.push(Item::Spacer);
    if current {
        row.push(Item::button("new-window", "plus", "New window"));
    }
    // Only a session of several windows has a level under it: one window
    // is the session itself.
    if session.windows.len() > 1 {
        let (symbol, help) =
            if expanded { ("chevron.down", "Hide windows") } else { ("chevron.right", "Windows") };
        row.push(Item::button(format!("level:{}", session.id), symbol, help));
    }
    row.push(Item::button(format!("end-session:{}", session.id), "xmark", "End"));
    row
}

/// A window, one level in under its session.
fn window_row(session: &str, window: &sessions::Window, phone: bool, current: bool) -> Vec<Item> {
    let name =
        if phone { format!("{}  {}", window.index, window.name) } else { window.name.clone() };
    let mut row = vec![Item::Indent, press(&name, &format!("window:{session}:{}", window.id))];
    if phone {
        row.insert(1, lead("macwindow"));
    }
    if phone && current && window.active {
        row.push(current_mark());
    }
    row.extend([Item::Spacer, Item::button(format!("end-window:{}", window.id), "xmark", "End")]);
    row
}

fn press(text: &str, id: &str) -> Item {
    Item::Text { text: text.into(), style: TextStyle::Body, press: Some(id.into()), help: None }
}

/// A phone row's leading mark, as the host list's rows have theirs.
fn lead(symbol: &str) -> Item {
    Item::Symbol { name: symbol.into(), tone: Tone::Secondary, help: None }
}

fn current_mark() -> Item {
    Item::Symbol { name: "checkmark".into(), tone: Tone::Secondary, help: Some("Current".into()) }
}

pub(crate) fn catalog() -> Vec<Command> {
    let mut commands = vec![
        Command { id: "detach".into(), title: "Detach Session".into(), chord: None },
        chord("newWindow", "New Window", "n", true, false, true),
        chord("previousWindow", "Previous Window", "[", false, true, true),
        chord("nextWindow", "Next Window", "]", false, true, true),
        chord("splitHorizontal", "Split Left and Right", "\\", false, false, true),
        chord("splitVertical", "Split Top and Bottom", "\\", true, false, true),
        chord("zoom", "Zoom Pane", "enter", true, false, true),
        chord("focusLeft", "Focus Pane Left", "h", false, true, true),
        chord("focusDown", "Focus Pane Down", "j", false, true, true),
        chord("focusUp", "Focus Pane Up", "k", false, true, true),
        chord("focusRight", "Focus Pane Right", "l", false, true, true),
    ];
    for number in 1..=4 {
        commands.push(chord(
            &format!("session{number}"),
            &format!("Session {number}"),
            &number.to_string(),
            false,
            true,
            false,
        ));
    }
    commands
}

fn chord(id: &str, title: &str, key: &str, shift: bool, alt: bool, command: bool) -> Command {
    Command {
        id: id.into(),
        title: title.into(),
        chord: Some(Chord { key: key.into(), shift, alt, command }),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use cordis_plugin::Attachment;
    use cordis_plugin::testing::{Blank, FakeHost, FakeLease};

    use super::*;
    use crate::fixtures::{info, opened};

    #[test]
    /// Hidden, the inspector draws nothing; the list was already being read
    /// in the background since the tab opened (the watch, its listener, then
    /// the read).
    fn the_inspector_draws_nothing_until_it_is_shown() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let (_, mut tab) = opened("lab", &host, Some(Arc::clone(&lease)), Blank::shared());
        assert_eq!(tab.inspector(), Panel::default());
        assert_eq!(host.spawned.load(Ordering::SeqCst), 3);
        tab.shown(true);
        assert!(lease.commands().is_empty());
        assert!(tab.inspector().rows.iter().any(|row| {
            row.iter().any(|item| matches!(item, Item::Text { text, .. } if text == "Shell"))
        }));
    }

    #[test]
    fn refresh_and_add_share_each_section_header() {
        let host = Arc::new(FakeHost::default());
        let (_, tab) = opened("lab", &host, Some(FakeLease::new()), Blank::shared());
        let panel = tab.core.panel();
        assert!(panel.toolbar.is_empty());
        for (row, refresh, add) in [(0, "refresh-tab", "new-shell"), (3, "refresh", "new")] {
            assert!(matches!(
                panel.rows[row].as_slice(),
                [Item::Header(_), Item::Spacer, Item::Button { id, .. }, Item::Button { id: last, .. }]
                    if id == refresh && last == add
            ));
        }
    }

    fn windowed(id: &str, name: &str) -> Session {
        let window =
            |id| sessions::Window { id, index: id, name: "zsh".into(), active: false, panes: 1 };
        Session { windows: vec![window(1), window(2)], ..info(id, name) }
    }

    fn toolbar_ids(panel: &Panel) -> Vec<String> {
        panel
            .toolbar
            .iter()
            .filter_map(|item| match item {
                Item::Button { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    fn row_ids(panel: &Panel) -> Vec<Vec<String>> {
        panel
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .filter_map(|item| match item {
                        Item::Text { press: Some(id), .. } | Item::Button { id, .. } => {
                            Some(id.clone())
                        }
                        Item::Indent => Some("indent".into()),
                        _ => None,
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn phone_checks_only_the_active_visible_level() {
        let host = Arc::new(FakeHost::default());
        let (_, mut tab) = opened("lab", &host, None, Blank::shared());
        let mut dev = windowed("$1", "dev");
        dev.windows[1].active = true;
        tab.core.set_sessions(vec![dev]);
        tab.core.set_shell("$1");
        let selected = |panel: &Panel| {
            panel
                .rows
                .iter()
                .filter(|row| {
                    row.iter().any(|i| matches!(i,Item::Symbol{name,..} if name=="checkmark"))
                })
                .flat_map(|row| {
                    row.iter().filter_map(|item| match item {
                        Item::Text { press: Some(id), .. } => Some(id.clone()),
                        _ => None,
                    })
                })
                .collect::<Vec<_>>()
        };
        let panel = tab.core.panel_for(true);
        assert_eq!(selected(&panel), ["session:$1"]);
        assert_eq!(row_ids(&panel).last().unwrap(), &["new"]);
        tab.event(cordis_plugin::PanelEvent::Press("level:$1".into()));
        assert_eq!(selected(&tab.core.panel_for(true)), ["window:$1:2"]);
    }

    #[test]
    fn only_the_attached_sessions_row_offers_a_new_window() {
        let host = Arc::new(FakeHost::default());
        let (_, tab) = opened("lab", &host, None, Blank::shared());
        tab.core.set_sessions(vec![windowed("$1", "dev"), windowed("$2", "ops")]);
        let offers = |cx: &Panel| row_ids(cx).iter().flatten().any(|id| id == "new-window");
        assert!(!offers(&tab.core.panel()));
        tab.core.set_shell("$1");
        let panel = tab.core.panel();
        let dev = row_ids(&panel)
            .into_iter()
            .find(|row| row.first().is_some_and(|id| id == "session:$1"))
            .unwrap();
        assert_eq!(dev, ["session:$1", "new-window", "level:$1", "end-session:$1"]);
        assert!(toolbar_ids(&panel).iter().all(|id| id != "back"), "no second page");
    }

    /// The chevron shows a session's windows under it, one level in, and
    /// the list stays the list: the other sessions are still there.
    #[test]
    fn a_sessions_chevron_shows_its_windows_under_it_and_hides_them_again() {
        let host = Arc::new(FakeHost::default());
        let (_, mut tab) = opened("lab", &host, None, Blank::shared());
        tab.core.set_sessions(vec![windowed("$1", "dev"), windowed("$2", "ops")]);
        let sessions_and_windows = |tab: &crate::TmuxTab| {
            row_ids(&tab.core.panel())
                .into_iter()
                .filter(|row| {
                    row.first().is_some_and(|id| id.starts_with("session:") || id == "indent")
                })
                .map(|row| row[..2.min(row.len())].join(" "))
                .collect::<Vec<_>>()
        };
        assert_eq!(sessions_and_windows(&tab), ["session:$1 level:$1", "session:$2 level:$2"]);
        tab.event(cordis_plugin::PanelEvent::Press("level:$1".into()));
        assert_eq!(
            sessions_and_windows(&tab),
            [
                "session:$1 level:$1",
                "indent window:$1:1",
                "indent window:$1:2",
                "session:$2 level:$2"
            ]
        );
        let chevron = tab.core.panel().rows.into_iter().flatten().find_map(|item| match item {
            Item::Button { id, symbol, .. } if id == "level:$1" => Some(symbol),
            _ => None,
        });
        assert_eq!(chevron.as_deref(), Some("chevron.down"));
        tab.event(cordis_plugin::PanelEvent::Press("level:$1".into()));
        assert_eq!(sessions_and_windows(&tab), ["session:$1 level:$1", "session:$2 level:$2"]);
    }

    #[test]
    fn an_attached_shell_offers_its_commands_and_the_sessions_real_names() {
        let host = Arc::new(FakeHost::default());
        let (_, tab) = opened("lab", &host, None, Blank::shared());
        tab.core.set_sessions(vec![info("$1", "dev"), info("$2", "ops")]);
        let titles: Vec<_> = tab.commands().into_iter().map(|offer| offer.title).collect();
        assert_eq!(titles, ["dev", "ops"]);
        tab.core.set_shell("$1");
        assert!(tab.commands().iter().any(|offer| offer.id == "detach"));
        assert!(tab.commands().iter().any(|offer| offer.title == "dev"));
        assert_eq!(tab.mark().unwrap().title, "$1");
    }

    #[test]
    fn a_sessions_row_switches_and_its_chevron_opens_the_windows() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let (_, mut tab) = opened("lab", &host, Some(lease), Blank::shared());
        tab.core.set_sessions(vec![windowed("$1", "dev")]);
        let row = tab.core.panel().rows.into_iter().last().unwrap();
        assert!(matches!(&row[0], Item::Text { press: Some(id), .. } if id == "session:$1"));
        assert!(row.iter().any(|item| matches!(item, Item::Button { id, .. } if id == "level:$1")));
        let spawned = host.spawned.load(Ordering::SeqCst);
        tab.event(cordis_plugin::PanelEvent::Press("session:$1".into()));
        assert!(tab.core.busy());
        assert_eq!(host.spawned.load(Ordering::SeqCst), spawned + 1);
        assert!(tab.core.lock().expanded.is_empty(), "a press switches; it does not open");
    }
}
