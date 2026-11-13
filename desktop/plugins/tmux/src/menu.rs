//! A row's menu (`TmuxPicker`'s context menus), renaming, and New shell.
//!
//! The menu is words — a menu is not window chrome — and the host draws it.
//! A rename is a question with one field; tmux does the renaming, through
//! the same quoting and checks as every other line here.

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
    RenameWindow { id: u32, name: String },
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
        let mut actions = vec![RowAction::RenameWindow { id: window, name: found.name.clone() }];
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
            RowAction::RenameShell => self.rename_shell().await,
            RowAction::RenameSession { id, name } => self.rename_session(id, name).await,
            RowAction::RenameWindow { id, name } => self.rename_window(id, name).await,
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

    /// The tab's own name. Empty gives the name back to the host.
    async fn rename_shell(&self) {
        if let Some(name) = self.host.ask_text("Rename Shell", "Rename", "").await {
            self.surface.rename(name.trim());
        }
    }

    pub(crate) async fn rename_session(self: &Arc<Self>, id: String, previous: String) {
        let Some(name) = self.host.ask_text("Rename Session", "Rename", &previous).await else {
            return;
        };
        let name = name.trim().to_owned();
        // Clearing the field is not a rename: tmux refuses an empty name.
        if name.is_empty() || name == previous || !self.begin() {
            return;
        }
        let result = self.rename_on_server(commands::rename_session(&id, &name)).await;
        if result.is_ok() && self.shell_is(&id) {
            self.lock().shell_name = name;
        }
        self.finish(result);
    }

    pub(crate) async fn rename_window(self: &Arc<Self>, id: u32, previous: String) {
        let Some(name) = self.host.ask_text("Rename Window", "Rename", &previous).await else {
            return;
        };
        let name = name.trim().to_owned();
        if name == previous || !self.begin() {
            return;
        }
        let result = self.rename_on_server(commands::rename_window(id, &name)).await;
        self.finish(result);
    }

    /// Runs a rename line, then lists again so every terminal shows the name.
    async fn rename_on_server(&self, command: Option<String>) -> Result<(), String> {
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
    fn a_session_rename_is_asked_then_sent_quoted_and_a_cancel_or_blank_sends_nothing() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let (_, tab) = opened("lab", &host, Some(Arc::clone(&lease)), Blank::shared());
        tab.core.set_shell("$1");
        block_on(tab.core.rename_session("$1".into(), "dev".into()));
        assert_eq!(
            host.texts.lock().unwrap()[0],
            ("Rename Session".into(), "Rename".into(), "dev".into())
        );
        for blank in ["  ", "dev"] {
            *host.typed.lock().unwrap() = Some(blank.into());
            block_on(tab.core.rename_session("$1".into(), "dev".into()));
        }
        assert!(lease.commands().is_empty());
        *host.typed.lock().unwrap() = Some(" it's ".into());
        block_on(tab.core.rename_session("$1".into(), "dev".into()));
        assert_eq!(lease.commands()[0], r"tmux rename-session -t '$1' 'it'\''s'");
        assert_eq!(tab.mark().unwrap().title, "it's");
        assert!(!tab.core.busy());
    }

    #[test]
    fn a_window_rename_refuses_a_control_character_and_says_so() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let (_, tab) = opened("lab", &host, Some(Arc::clone(&lease)), Blank::shared());
        *host.typed.lock().unwrap() = Some("bad\u{7}".into());
        block_on(tab.core.rename_window(4, "zsh".into()));
        assert!(lease.commands().is_empty());
        assert_eq!(tab.core.lock().error.as_deref(), Some(commands::REJECTED));
        *host.typed.lock().unwrap() = Some("logs".into());
        block_on(tab.core.rename_window(4, "zsh".into()));
        assert_eq!(lease.commands()[0], "tmux rename-window -t @4 'logs'");
    }

    #[test]
    fn the_shell_is_renamed_on_the_tab_and_new_shell_opens_one_beside_it() {
        let host = Arc::new(FakeHost::default());
        let surface = Blank::shared();
        let (_, mut tab) = opened("lab", &host, None, Arc::clone(&surface));
        *host.typed.lock().unwrap() = Some(" build ".into());
        block_on(tab.core.act(RowAction::RenameShell));
        assert_eq!(surface.renamed.lock().unwrap().as_slice(), ["build"]);
        tab.event(PanelEvent::Press("new-shell".into()));
        assert_eq!(surface.new_shells.load(Ordering::SeqCst), 1);
        assert!(surface.dismissed.load(Ordering::SeqCst));
    }
}
