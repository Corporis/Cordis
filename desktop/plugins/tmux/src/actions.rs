//! Commands, panel presses, and creating or ending sessions and windows.

use std::sync::Arc;

use cordis_plugin::{BoxFuture, PanelEvent};

use crate::commands;
use crate::sessions::{self, Session};
use crate::state::Core;

impl Core {
    pub(crate) fn command(self: &Arc<Self>, id: &str) {
        match id {
            "detach" => self.show_shell(),
            "newWindow" => self.run_on(commands::new_window),
            "previousWindow" => self.run_on(|session| commands::cycle_window(session, false)),
            "nextWindow" => self.run_on(|session| commands::cycle_window(session, true)),
            "splitHorizontal" => self.run_on(|session| commands::split(session, true)),
            "splitVertical" => self.run_on(|session| commands::split(session, false)),
            "zoom" => self.run_on(commands::zoom),
            "focusLeft" => self.run_on(|session| commands::select_pane(session, "-L")),
            "focusDown" => self.run_on(|session| commands::select_pane(session, "-D")),
            "focusUp" => self.run_on(|session| commands::select_pane(session, "-U")),
            "focusRight" => self.run_on(|session| commands::select_pane(session, "-R")),
            other => {
                if let Some(number) = other.strip_prefix("session")
                    && let Ok(index) = number.parse::<usize>()
                    && let Some(session) = self.listed().into_iter().nth(index.wrapping_sub(1))
                {
                    self.choose(session, None);
                }
            }
        }
    }

    pub(crate) fn run_on(self: &Arc<Self>, command: impl Fn(&str) -> Option<String>) {
        let Some(id) = self.shell_session() else {
            self.fail(commands::REJECTED);
            return;
        };
        let Some(text) = command(&id) else {
            self.fail(commands::REJECTED);
            return;
        };
        if !self.begin() {
            return;
        }
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            let result = async {
                let lease = core.lease().ok_or("Not connected.")?;
                sessions::capture(lease.as_ref(), &text).await.map(|_| ())
            }
            .await;
            core.finish(result);
        }));
    }

    pub(crate) fn event(self: &Arc<Self>, event: PanelEvent) {
        match event {
            PanelEvent::Press(id) => self.press(&id),
            PanelEvent::Menu(id) => self.row_menu(&id),
            PanelEvent::Edited { id, value } => {
                let mut state = self.lock();
                let Some((_, previous)) = state.editing.take_if(|(target, _)| target == &id) else {
                    return;
                };
                drop(state);
                if let Some(value) = value {
                    let name = value.trim();
                    if id == "shell" {
                        self.surface.rename(name);
                    } else if !name.is_empty() && name != previous {
                        self.submit_name(id, name.to_owned());
                    }
                }
            }
        }
    }

    /// tmux was not found: ask where it is, keep that as Settings would,
    /// and look again on every host.
    fn locate(self: &Arc<Self>) {
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            let named = core.shared.named().unwrap_or_default();
            let Some(named) = core.host.ask_text("tmux Path", "Use", &named).await else {
                return;
            };
            if crate::locate::keep(core.host.as_ref(), &named) {
                core.shared.look_again();
            }
        }));
    }

    fn press(self: &Arc<Self>, id: &str) {
        if matches!(id, "refresh" | "refresh-tab") {
            self.refresh();
        } else if id == "locate" {
            self.locate();
        } else if id == "shell" {
            self.show_shell();
        } else if id == "new" {
            if self.has_lease() {
                self.lock().editing = Some(("new".into(), String::new()));
            } else {
                self.fail("Not connected.");
            }
        } else if id == "new-shell" {
            self.new_shell();
        } else if id == "new-window" {
            self.command("newWindow");
        } else if let Some(session) = id.strip_prefix("level:") {
            // Its windows open under it, or close again.
            let mut state = self.lock();
            if !state.expanded.remove(session) {
                state.expanded.insert(session.to_owned());
            }
        } else if let Some(session) = id.strip_prefix("session:") {
            // Switched to, a session shows its own active window: naming
            // that window too would be one more trip to the server, the
            // list busy until it answered.
            if let Some(chosen) = self.listed().into_iter().find(|item| item.id == session) {
                self.choose(chosen, None);
            }
        } else if let Some(rest) = id.strip_prefix("window:")
            && let Some((session, window)) = rest.split_once(':')
            && let Ok(window) = window.parse()
            && let Some(chosen) = self.listed().into_iter().find(|item| item.id == session)
        {
            self.choose(chosen, Some(window));
        } else if let Some(session) = id.strip_prefix("end-session:") {
            self.spawn_end(session.to_owned());
        } else if let Some(window) = id.strip_prefix("end-window:")
            && let Ok(window) = window.parse::<u32>()
        {
            self.spawn_end_window(window);
        }
    }

    pub(crate) fn submit_name(self: &Arc<Self>, id: String, name: String) {
        let mut state = self.lock();
        if state.closed {
            return;
        }
        if state.busy {
            state.queued_edits.push_back((id, name));
            return;
        }
        state.busy = true;
        state.error = None;
        drop(state);
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            let result = core.apply_name(&id, &name).await;
            core.finish(result);
            core.host.refresh();
        }));
    }

    pub(crate) async fn apply_name(self: &Arc<Self>, id: &str, name: &str) -> Result<(), String> {
        if id == "new" {
            return self.create_session(name).await;
        }
        if let Some(session) = id.strip_prefix("session:") {
            self.rename_on_server(commands::rename_session(session, name)).await?;
            let mut state = self.lock();
            if state.shell_session.as_deref() == Some(session) {
                state.shell_name = name.to_owned();
            }
            return Ok(());
        }
        let window = id
            .strip_prefix("window:")
            .and_then(|target| target.split_once(':'))
            .and_then(|(_, window)| window.parse().ok())
            .ok_or(commands::REJECTED)?;
        self.rename_on_server(commands::rename_window(window, name)).await
    }

    async fn create_session(self: &Arc<Self>, name: &str) -> Result<(), String> {
        let directory = self.surface.directory();
        let lease = self.lease().ok_or("Not connected.")?;
        let mut creation = {
            let mut state = self.lock();
            std::mem::take(&mut state.creation)
        };
        let core = Arc::clone(self);
        let result = creation
            .perform(
                name,
                {
                    let lease = Arc::clone(&lease);
                    let directory = directory.clone();
                    move |name| {
                        let lease = Arc::clone(&lease);
                        let directory = directory.clone();
                        Box::pin(async move {
                            let command =
                                sessions::new_session_command(&name, directory.as_deref())?;
                            let text = sessions::capture(lease.as_ref(), &command).await?;
                            let (id, name) = sessions::parse_created(&text)
                                .ok_or_else(|| "tmux did not name the session".to_owned())?;
                            Ok(Session { id, name, attached: false, windows: Vec::new() })
                        }) as BoxFuture<_>
                    }
                },
                {
                    let core = Arc::clone(&core);
                    move |session| {
                        let core = Arc::clone(&core);
                        Box::pin(async move { core.open_session(session, None).await })
                            as BoxFuture<_>
                    }
                },
            )
            .await;
        self.lock().creation = creation;
        let session = result?;
        self.adopt(&session);
        Ok(())
    }

    pub(crate) fn spawn_end(self: &Arc<Self>, id: String) {
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move { core.end_session(id).await }));
    }

    pub(crate) async fn end_session(self: &Arc<Self>, id: String) {
        if !self.host.confirm("End this session?", "End").await || !self.begin() {
            return;
        }
        let result = self.kill_session(&id).await;
        self.finish(result);
    }

    pub(crate) async fn kill_session(&self, id: &str) -> Result<(), String> {
        let lease = self.lease().ok_or("Not connected.")?;
        let command = commands::kill_session(id).ok_or(commands::REJECTED)?;
        sessions::capture(lease.as_ref(), &command).await?;
        if self.shell_is(id) {
            self.hold();
            self.note_shell(None, None);
        }
        if let Some(other) = self.shared.owner(&self.host_id, id) {
            other.hold();
            other.note_shell(None, None);
        }
        if let Ok(listed) = sessions::load(lease.as_ref()).await {
            self.store(listed);
        }
        Ok(())
    }

    pub(crate) fn spawn_end_window(self: &Arc<Self>, id: u32) {
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move { core.end_window(id).await }));
    }

    pub(crate) async fn end_window(self: &Arc<Self>, id: u32) {
        if !self.host.confirm("End this window?", "End").await || !self.begin() {
            return;
        }
        let result = async {
            let lease = self.lease().ok_or("Not connected.")?;
            sessions::capture(lease.as_ref(), &commands::kill_window(id)).await?;
            if let Ok(listed) = sessions::load(lease.as_ref()).await {
                self.store(listed);
            }
            Ok(())
        }
        .await;
        self.finish(result);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use cordis_plugin::Attachment;
    use cordis_plugin::testing::{Blank, FakeHost, FakeLease, block_on};

    use super::*;
    use crate::fixtures::opened;

    #[test]
    fn the_plus_opens_a_field_and_only_a_submitted_name_creates_a_session() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let (_, mut tab) = opened("lab", &host, Some(lease.clone()), Blank::shared());
        let spawned = host.spawned.load(Ordering::SeqCst);
        for value in [None, Some("   "), Some("work")] {
            tab.event(PanelEvent::Press("new".into()));
            assert!(tab.core.panel().rows.iter().flatten().any(|item|
                matches!(item, cordis_plugin::ui::Item::Edit { id, initial } if id == "new" && initial.is_empty())));
            assert_eq!(host.spawned.load(Ordering::SeqCst), spawned);
            tab.event(PanelEvent::Edited { id: "new".into(), value: value.map(str::to_owned) });
        }
        assert_eq!(host.spawned.load(Ordering::SeqCst), spawned + 1);
        let _ = block_on(tab.core.apply_name("new", "work"));
        assert_eq!(lease.commands(), [sessions::new_session_command("work", None).unwrap()]);
    }

    #[test]
    fn a_new_window_is_made_only_in_the_session_this_shell_is_attached_to() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let (_, mut tab) = opened("lab", &host, Some(lease), Blank::shared());
        let spawned = host.spawned.load(Ordering::SeqCst);
        tab.event(PanelEvent::Press("new-window".into()));
        assert_eq!(tab.core.lock().error.as_deref(), Some(commands::REJECTED));
        assert_eq!(host.spawned.load(Ordering::SeqCst), spawned);
        tab.core.set_shell("$1");
        tab.event(PanelEvent::Press("new-window".into()));
        assert!(tab.core.busy());
        assert_eq!(host.spawned.load(Ordering::SeqCst), spawned + 1);
    }

    #[test]
    fn ending_asks_and_a_refusal_sends_nothing() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let (_, tab) = opened("lab", &host, Some(Arc::clone(&lease)), Blank::shared());
        block_on(tab.core.end_session("$1".into()));
        assert_eq!(
            host.asked.lock().unwrap().as_slice(),
            [("End this session?".into(), "End".into())]
        );
        assert!(lease.commands().is_empty());
        host.allow.store(true, Ordering::SeqCst);
        block_on(tab.core.end_session("$1".into()));
        assert!(lease.commands().iter().any(|command| command == "tmux kill-session -t '$1'"));
    }
}
