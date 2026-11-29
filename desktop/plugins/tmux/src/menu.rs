//! A row's menu (`TmuxPicker`'s context menus), renaming, and New shell.
//!
//! The menu is words — a menu is not window chrome — and the host draws it.
//! A rename opens an editor on the chosen row.

use std::sync::Arc;

use tether_plugin::MenuItem;

use crate::commands;
use crate::sessions;
use crate::state::Core;

/// What a row's menu offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RowAction {
    RenameShell,
    RenameSession { id: String, name: String },
    RenameWindow { session: String, id: u32, name: String },
    Detach,
    EndSession(String),
    EndWindow(u32),
}

impl RowAction {
    pub(crate) fn title(&self) -> &'static str {
        match self {
            Self::RenameShell | Self::RenameSession { .. } | Self::RenameWindow { .. } => "Rename",
            Self::Detach => "Detach Session",
            Self::EndSession(_) => "End Session…",
            Self::EndWindow(_) => "End Window…",
        }
    }
}

impl Core {
    /// What a secondary click on the row that carried `id` offers, in order.
    pub(crate) fn row_actions(&self, id: &str) -> Vec<RowAction> {
        if id == "shell" {
            return vec![RowAction::RenameShell];
        }
        if let Some(session) = id.strip_prefix("session:").or_else(|| id.strip_prefix("level:")) {
            return self.session_actions(session);
        }
        let Some((session, window)) = id.strip_prefix("window:").and_then(|id| id.split_once(':'))
        else {
            return Vec::new();
        };
        window.parse().map_or_else(|_| Vec::new(), |window| self.window_actions(session, window))
    }

    fn session_actions(&self, id: &str) -> Vec<RowAction> {
        let Some(session) = self.listed().into_iter().find(|session| session.id == id) else {
            return Vec::new();
        };
        let mut actions =
            vec![RowAction::RenameSession { id: session.id.clone(), name: session.name }];
        if self.shell_is(&session.id) {
            actions.push(RowAction::Detach);
        }
        actions.push(RowAction::EndSession(session.id));
        actions
    }

    fn window_actions(&self, session: &str, window: u32) -> Vec<RowAction> {
        let listed = self.listed();
        let Some(windows) = listed.iter().find(|item| item.id == session).map(|item| &item.windows)
        else {
            return Vec::new();
        };
        let Some(found) = windows.iter().find(|item| item.id == window) else { return Vec::new() };
        let mut actions = vec![RowAction::RenameWindow {
            session: session.into(),
            id: window,
            name: found.name.clone(),
        }];
        // The last window is the session; that one ends from the level above.
        if windows.len() > 1 {
            actions.push(RowAction::EndWindow(window));
        }
        actions
    }

    /// Shows the row's menu at the pointer, and does what was chosen.
    pub(crate) fn row_menu(self: &Arc<Self>, id: &str) {
        let actions = self.row_actions(id);
        if actions.is_empty() {
            return;
        }
        let chosen =
            self.host.menu(actions.iter().map(|action| MenuItem::item(action.title())).collect());
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            if let Some(action) = chosen.await.and_then(|index| actions.into_iter().nth(index)) {
                core.act(action).await;
            }
        }));
    }

    pub(crate) async fn act(self: &Arc<Self>, action: RowAction) {
        match action {
            RowAction::RenameShell => self.edit_row("shell".into(), String::new()),
            RowAction::RenameSession { id, name } => self.edit_row(format!("session:{id}"), name),
            RowAction::RenameWindow { session, id, name } => {
                self.edit_row(format!("window:{session}:{id}"), name)
            }
            RowAction::Detach => {
                self.show_shell();
                self.surface.dismiss();
            }
            RowAction::EndSession(id) => self.end_session(id).await,
            RowAction::EndWindow(id) => self.end_window(id).await,
        }
    }

    /// Another shell on this host, and the picker out of its way.
    pub(crate) fn new_shell(&self) {
        self.surface.new_shell();
        self.surface.dismiss();
    }

    fn edit_row(&self, id: String, name: String) {
        self.lock().editing = Some((id, name));
        self.host.refresh();
    }

    /// Runs a rename line, then lists again so every terminal shows the name.
    pub(crate) async fn rename_on_server(&self, command: Option<String>) -> Result<(), String> {
        let command = command.ok_or(commands::REJECTED)?;
        let lease = self.lease().ok_or("Not connected.")?;
        sessions::capture(lease.as_ref(), &command).await?;
        if let Ok(listed) = sessions::load(lease.as_ref()).await {
            self.store(listed);
        }
        self.host.refresh();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use tether_plugin::testing::{Blank, FakeHost, FakeLease, block_on};
    use tether_plugin::{Attachment, PanelEvent};

    use super::*;
    use crate::fixtures::{info, opened};
    use crate::sessions::{Session, Window};

    fn windowed(id: &str, name: &str, count: u32) -> Session {
        let window = |id| Window { id, index: id, name: format!("w{id}"), active: false, panes: 1 };
        Session { windows: (1..=count).map(window).collect(), ..info(id, name) }
    }

    fn titles(host: &FakeHost) -> Vec<Vec<String>> {
        let menus = host.menus.lock().unwrap().clone();
        let title = |item: &MenuItem| match item {
            MenuItem::Item { title, .. } => title.clone(),
            MenuItem::Separator => "-".into(),
        };
        menus.iter().map(|menu| menu.iter().map(title).collect()).collect()
    }

    #[test]
    fn a_right_click_on_each_row_offers_what_the_mac_picker_does() {
        let host = Arc::new(FakeHost::default());
        let (_, mut tab) = opened("lab", &host, None, Blank::shared());
        tab.core.set_sessions(vec![windowed("$1", "dev", 2), windowed("$2", "ops", 1)]);
        tab.core.set_shell("$1");
        for id in ["shell", "level:$1", "session:$2", "window:$1:1", "window:$2:1", "nothing"] {
            tab.event(PanelEvent::Menu(id.into()));
        }
        assert_eq!(
            titles(&host),
            [
                vec!["Rename"],
                vec!["Rename", "Detach Session", "End Session…"],
                vec!["Rename", "End Session…"],
                vec!["Rename", "End Window…"],
                vec!["Rename"],
            ]
        );
    }

    #[test]
    fn a_session_edit_is_inline_and_only_a_changed_name_is_sent() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let (_, mut tab) = opened("lab", &host, Some(Arc::clone(&lease)), Blank::shared());
        tab.core.set_sessions(vec![info("$1", "dev")]);
        let spawned = host.spawned.load(Ordering::SeqCst);
        for value in [None, Some("  "), Some("dev")] {
            block_on(
                tab.core.act(RowAction::RenameSession { id: "$1".into(), name: "dev".into() }),
            );
            assert!(tab.core.panel().rows.iter().flatten().any(|item|
                matches!(item, tether_plugin::ui::Item::Edit { id, initial } if id == "session:$1" && initial == "dev")));
            tab.event(PanelEvent::Edited {
                id: "session:$1".into(),
                value: value.map(str::to_owned),
            });
        }
        assert_eq!(host.spawned.load(Ordering::SeqCst), spawned);
        assert!(host.texts.lock().unwrap().is_empty());
        tab.core.set_shell("$1");
        block_on(tab.core.apply_name("session:$1", "it's")).unwrap();
        assert_eq!(lease.commands()[0], commands::rename_session("$1", "it's").unwrap());
        assert_eq!(tab.mark().unwrap().title, "it's");
    }

    #[test]
    fn a_window_rename_refuses_control_characters() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let (_, tab) = opened("lab", &host, Some(Arc::clone(&lease)), Blank::shared());
        assert_eq!(
            block_on(tab.core.apply_name("window:$1:4", "bad\u{7}")),
            Err(commands::REJECTED.into())
        );
        assert!(lease.commands().is_empty());
        block_on(tab.core.apply_name("window:$1:4", "logs")).unwrap();
        assert_eq!(lease.commands()[0], "tmux rename-window -t @4 'logs'");
    }

    #[test]
    fn the_shell_is_renamed_on_the_tab_and_new_shell_opens_one_beside_it() {
        let host = Arc::new(FakeHost::default());
        let surface = Blank::shared();
        let (_, mut tab) = opened("lab", &host, None, Arc::clone(&surface));
        block_on(tab.core.act(RowAction::RenameShell));
        tab.event(PanelEvent::Edited { id: "shell".into(), value: Some(" build ".into()) });
        assert_eq!(surface.renamed.lock().unwrap().as_slice(), ["build"]);
        tab.event(PanelEvent::Press("new-shell".into()));
        assert_eq!(surface.new_shells.load(Ordering::SeqCst), 1);
        assert!(surface.dismissed.load(Ordering::SeqCst));
    }
}
