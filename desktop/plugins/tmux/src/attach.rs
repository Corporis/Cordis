//! Reading the list, and attaching this terminal to a session or leaving one.

use std::sync::Arc;
use std::time::Duration;

use cordis_plugin::Lease;

use crate::client::client_of;
use crate::sessions::{self, Session};
use crate::state::{Core, Resume};
use crate::{clients, commands};

/// Said when this terminal's tty is not known and tmux has clients.
const NO_NAME: &str = "This terminal has no name yet.";
/// Said when nothing shows that the shell would read the attach.
const NO_PROMPT: &str = "The shell's prompt cannot be seen from here.";
/// How often, and how far apart, a shell just dialled is asked whether it
/// has come to its prompt.
const STARTING: (usize, Duration) = (15, Duration::from_millis(200));
/// How often, and how far apart, a tab's tty is asked for before a chosen
/// session goes on without it. A local shell's is known or never will be.
const NAMING: (usize, Duration) = (15, Duration::from_millis(200));
/// The same for a remote shell's, which the app looks up on its server:
/// as long as that look can take, since a busy server can be seconds
/// starting the command that looks.
const NAMING_REMOTE: (usize, Duration) = (100, Duration::from_millis(200));
/// Said when a program, not the shell, would read the attach.
const PROGRAM_IN_FRONT: &str = "A program is running in this terminal.";

/// The clients tmux lists now; none when there is no server or no answer.
async fn client_listing(lease: &dyn Lease) -> String {
    sessions::capture(lease, clients::LIST).await.unwrap_or_default()
}

impl Core {
    pub(crate) fn refresh(self: &Arc<Self>) {
        if self.is_closed() {
            return;
        }
        let remembered = self.shared.remembered(&self.host_id);
        let lease = {
            let mut state = self.lock();
            if !state.loaded && state.sessions.is_empty() && !remembered.is_empty() {
                state.sessions = remembered;
            }
            if state.lease.is_none() {
                state.error = Some("Not connected.".into());
                return;
            }
            if state.busy {
                state.refresh_pending = true;
                return;
            }
            state.busy = true;
            state.error = None;
            state.lease.clone()
        };
        let Some(lease) = lease else { return };
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            let result = core.sync(lease).await;
            core.finish(result);
        }));
    }

    /// Reads the list, then attaches the session a dropped connection or a
    /// restored tab left to come back to. That is tried once, on this read.
    pub(crate) async fn sync(self: &Arc<Self>, lease: Arc<dyn Lease>) -> Result<(), String> {
        let resume = {
            let mut state = self.lock();
            let resume = state.resume.take();
            #[cfg(windows)]
            {
                state.resuming = resume.clone();
            }
            resume
        };
        #[cfg(windows)]
        let attempted = resume.is_some();
        let result = match (self.reload(lease).await, resume) {
            (Ok(()), Some(resume)) => self.resume(resume).await,
            #[cfg(windows)]
            (Err(error), Some(resume)) => {
                // A failed read could not tell us that the saved session is gone.
                self.lock().resume.get_or_insert(resume);
                Err(error)
            }
            (result, _) => result,
        };
        #[cfg(windows)]
        if attempted {
            self.lock().resuming = None;
            self.host.refresh();
        }
        result
    }

    /// Nothing when this terminal already shows a session — its shell may
    /// have started tmux itself — or the session ended, or another tab has it.
    async fn resume(&self, resume: Resume) -> Result<(), String> {
        if self.is_closed() || self.shell_session().is_some() {
            return Ok(());
        }
        let Some(session) = self
            .listed()
            .into_iter()
            .find(|session| session.id == resume.id && session.name == resume.name)
        else {
            return Ok(());
        };
        if self.shared.owner(&self.host_id, &session.id).is_some() {
            return Ok(());
        }
        // A shell still reading its start files is not at its prompt yet.
        let (tries, pause) = STARTING;
        for _ in 1..tries {
            match self.open_session(session.clone(), None).await {
                Err(error) if error == PROGRAM_IN_FRONT && !self.is_closed() => {
                    self.host.sleep(pause).await;
                }
                done => return done,
            }
        }
        self.open_session(session, None).await
    }

    pub(crate) async fn reload(self: &Arc<Self>, lease: Arc<dyn Lease>) -> Result<(), String> {
        match sessions::load(lease.as_ref()).await {
            Ok(listed) => {
                let running = !listed.is_empty();
                self.store(listed);
                self.pass_images(lease.as_ref(), running).await;
                self.note_own_client(lease).await;
                Ok(())
            }
            Err(sessions::LoadFail::Missing(error)) => {
                self.lock().missing = true;
                Err(error)
            }
            Err(sessions::LoadFail::Failed(error)) => Err(error),
        }
    }

    /// Once a connection, while its server runs: a server started again
    /// forgets the option, so an empty list asks again next time.
    async fn pass_images(&self, lease: &dyn Lease, running: bool) {
        let id = lease.id();
        if !running {
            self.lock().images_passed = None;
            return;
        }
        if self.lock().images_passed == Some(id) {
            return;
        }
        if sessions::capture(lease, sessions::PASS_IMAGES).await.is_ok() {
            self.lock().images_passed = Some(id);
        }
    }

    pub(crate) async fn note_own_client(&self, lease: Arc<dyn Lease>) {
        let Some(tty) = self.tty() else {
            if !self.is_closed() && self.lock().shell_tty.is_none() {
                self.note_shell(None, None);
            }
            return;
        };
        let epoch = self.bump_epoch();
        if let Ok(session) = client_of(lease.as_ref(), &tty).await
            && epoch == self.epoch()
            && !self.is_closed()
        {
            self.note_shell(Some(tty), session);
        }
    }

    pub(crate) fn connection_changed(self: &Arc<Self>, lease: Option<Arc<dyn Lease>>) {
        let lease = lease.map(|lease| crate::locate::Located::wrap(lease, &self.shared));
        let id = lease.as_ref().map(|lease| lease.id());
        let attached = self.attached();
        {
            let mut state = self.lock();
            if state.lease_id == id {
                return;
            }
            state.lease = lease.clone();
            state.lease_id = id;
            state.editing = None;
            state.queued_edits.clear();
            // Kept across the gap: the drop clears the shell, the redial
            // comes back to what it showed.
            if attached.is_some() {
                state.resume = attached;
            }
        }
        self.forget_shell();
        self.refresh();
        if lease.is_some() {
            self.shared.ensure_watch(Arc::clone(self));
        }
    }

    /// A session another tab shows is switched to by bringing that tab
    /// forward. The inspector stays open: it follows the tab in front.
    pub(crate) fn choose(self: &Arc<Self>, session: Session, window: Option<u32>) {
        if let Some(holder) = self.shared.owner(&self.host_id, &session.id)
            && !Arc::ptr_eq(&holder, self)
        {
            holder.surface.focus();
            if window.is_some() {
                holder.choose(session, window);
            }
            return;
        }
        if self.shell_is(&session.id) && window.is_none() {
            return;
        }
        if !self.has_lease() {
            self.fail("Not connected.");
            return;
        }
        if !self.begin() {
            return;
        }
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            let result = core.open_chosen(session, window).await;
            core.finish(result);
        }));
    }

    /// The session chosen in the list, in this terminal — or, with a
    /// program in front of its shell, in a new one beside it. An agent
    /// started straight from the shell would read a typed attach as a
    /// request; the new tab attaches at its own prompt, on its first read,
    /// as a redialled one comes back to its session.
    pub(crate) async fn open_chosen(
        &self,
        session: Session,
        window: Option<u32>,
    ) -> Result<(), String> {
        match self.open_session(session.clone(), window).await {
            Err(error) if error == PROGRAM_IN_FRONT && !self.is_closed() => {
                self.shared.hand_off(&self.host_id, Resume { id: session.id, name: session.name });
                self.surface.new_shell();
                Ok(())
            }
            done => done,
        }
    }

    pub(crate) fn claim_terminal(self: &Arc<Self>, terminal: &str) -> bool {
        let target = {
            let book = self.shared.lock();
            let mut matches = book
                .panes
                .get(&self.host_id)
                .into_iter()
                .flatten()
                .filter(|pane| pane.tty == terminal);
            let target = matches.next().cloned();
            if target.as_ref().is_some_and(|target| matches.any(|other| other != target)) {
                return false;
            }
            target
        };
        let Some(target) = target else {
            self.shared.look_for_panes(self);
            return false;
        };
        let Some(lease) = self.lease() else { return false };
        let showing = self.shell_is(&target.session);
        // A program in front would read the attach, and is not the terminal.
        if !showing
            && (self.shell_session().is_some()
                || self.surface.shell_waits() == Some(false)
                || self.shared.owner(&self.host_id, &target.session).is_some())
        {
            return false;
        }
        if !self.begin() {
            return false;
        }
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            let result = async {
                if core.is_closed() || core.lease().is_none_or(|current| current.id() != lease.id())
                {
                    return Err("Not connected.".into());
                }
                // The target came from tmux and its pane ID passed is_pane_id.
                sessions::capture(&*lease, &format!("tmux select-pane -t '{}'", target.pane))
                    .await?;
                if showing {
                    sessions::capture(&*lease, &commands::select_window(target.window)).await?;
                } else {
                    let session = match core
                        .listed()
                        .into_iter()
                        .find(|session| session.id == target.session)
                    {
                        Some(session) => session,
                        None => sessions::load(&*lease)
                            .await
                            .ok()
                            .into_iter()
                            .flatten()
                            .find(|session| session.id == target.session)
                            .ok_or("The tmux session closed.")?,
                    };
                    core.open_session(session, Some(target.window)).await?;
                }
                Ok(())
            }
            .await;
            core.finish(result);
        }));
        true
    }

    pub(crate) async fn open_session(
        &self,
        session: Session,
        window: Option<u32>,
    ) -> Result<(), String> {
        if self.is_closed() {
            return Ok(());
        }
        let lease = self.lease().ok_or("Not connected.")?;
        // A remote tty is looked up after connect. Attaching before that
        // answer would type into a client that is already there — or into
        // whatever program runs inside it.
        if let Some(tty) = self.wait_tty().await {
            return self.open_on(&lease, &tty, &session, window).await;
        }
        if self.is_closed() {
            return Ok(());
        }
        // No name, so a remote shell cannot be asked what is in front of it,
        // and a client that cannot be named stays put: switching one of
        // several would move a different terminal. Left is a local shell at
        // its prompt, beside a server whose clients are not it.
        if self.surface.shell_waits().is_none() {
            return Err(NO_NAME.into());
        }
        let listed = lease.execute(clients::LIST.to_owned()).await?;
        let before = clients::listing(listed.status, &listed.stdout, &listed.stderr);
        if !clients::idle(before.as_deref()) && !clients::no_server(&listed.stdout, &listed.stderr)
        {
            return Err(NO_NAME.into());
        }
        self.attach_by_typing(&session, window, self.surface.shell_waits())?;
        self.learn_tty(lease.as_ref(), None, &before.unwrap_or_default(), &session.id).await;
        Ok(())
    }

    /// Polls `list-clients` until the client this terminal just started on
    /// `session` shows, and keeps its tty so the next switch is
    /// `switch-client` rather than a line typed into tmux.
    async fn learn_tty(&self, lease: &dyn Lease, tty: Option<&str>, before: &str, session: &str) {
        let epoch = self.epoch();
        for _ in 0..15 {
            self.host.sleep(Duration::from_millis(200)).await;
            if self.is_closed() || self.shell_session().is_some() || self.epoch() != epoch {
                return;
            }
            let after = client_listing(lease).await;
            let known = tty.map(str::to_owned).or_else(|| self.surface.tty());
            let found = match known {
                Some(tty) => {
                    (clients::session_for(&tty, &after).as_deref() == Some(session)).then_some(tty)
                }
                None => clients::newcomer(before, &after, session),
            };
            if let Some(tty) = found {
                if self.epoch() == epoch {
                    self.note_shell(Some(tty), Some(session.to_owned()));
                }
                return;
            }
        }
    }

    pub(crate) async fn wait_tty(&self) -> Option<String> {
        if let Some(tty) = self.tty() {
            return Some(tty);
        }
        // Only a shell on another machine is one whose state the host cannot see.
        let remote = self.surface.shell_waits().is_none();
        let (tries, apart) = if remote { NAMING_REMOTE } else { NAMING };
        for _ in 0..tries {
            if self.is_closed() {
                return None;
            }
            self.host.sleep(apart).await;
            if let Some(tty) = self.tty() {
                return Some(tty);
            }
        }
        None
    }

    pub(crate) async fn open_on(
        &self,
        lease: &Arc<dyn Lease>,
        tty: &str,
        chosen: &Session,
        window: Option<u32>,
    ) -> Result<(), String> {
        if self.is_closed() {
            return Ok(());
        }
        let current = client_of(lease.as_ref(), tty).await?;
        if self.is_closed() {
            return Ok(());
        }
        self.note_shell(Some(tty.to_owned()), current.clone());
        if let Some(current) = current {
            if current == chosen.id {
                if let Some(window) = window {
                    sessions::capture(lease.as_ref(), &commands::select_window(window)).await?;
                }
                self.adopt(chosen);
                return Ok(());
            }
            let command = commands::switch_client(tty, &chosen.id).ok_or(commands::REJECTED)?;
            // Shown as chosen at once: the switch is one more round trip,
            // and the client it moves is known to be this terminal's.
            self.hold();
            self.note_shell(Some(tty.to_owned()), Some(chosen.id.clone()));
            self.adopt(chosen);
            if let Err(error) = sessions::capture(lease.as_ref(), &command).await {
                self.hold();
                self.note_shell(Some(tty.to_owned()), Some(current));
                return Err(error);
            }
            if self.is_closed() {
                return Ok(());
            }
            self.hold();
            if let Some(window) = window {
                sessions::capture(lease.as_ref(), &commands::select_window(window)).await?;
            }
            return Ok(());
        }
        // Not a client: the attach is typed at the prompt, if the prompt is
        // what would read it. The host knows for a local shell; a remote
        // one is asked on its own tty.
        let waits = match self.surface.shell_waits() {
            Some(waits) => Some(waits),
            None => crate::foreground::remote_shell_waits(lease.as_ref(), tty).await,
        };
        if self.is_closed() {
            return Ok(());
        }
        self.attach_by_typing(chosen, window, waits)?;
        // A hidden inspector polls infrequently. Remember the confirmed client
        // now so a link lost before its next poll can still resume this session.
        self.learn_tty(lease.as_ref(), Some(tty), "", &chosen.id).await;
        Ok(())
    }

    /// Types the attach at the shell's prompt, when `waits` says that is
    /// what would read it. A program in front takes the line as its own
    /// input — an agent runs it as a request — so not knowing is a refusal.
    fn attach_by_typing(
        &self,
        session: &Session,
        window: Option<u32>,
        waits: Option<bool>,
    ) -> Result<(), String> {
        match waits {
            Some(true) => {}
            Some(false) => return Err(PROGRAM_IN_FRONT.into()),
            None => return Err(NO_PROMPT.into()),
        }
        self.hold();
        let line =
            commands::attach_line(&session.name, &session.id, window).ok_or(commands::REJECTED)?;
        let place = self.lock().lease_id.and_then(|lease| self.shared.place(lease));
        let line = crate::locate::typed(place.as_ref(), self.shared.named().is_some(), &line);
        self.surface.run_line(&line);
        self.adopt(session);
        Ok(())
    }

    pub(crate) fn show_shell(self: &Arc<Self>) {
        if self.shell_session().is_none() {
            self.surface.dismiss();
            return;
        }
        if !self.begin() {
            return;
        }
        let core = Arc::clone(self);
        self.host.spawn(Box::pin(async move {
            let result = core.detach().await;
            if result.is_ok() {
                core.forget_shell();
                core.surface.dismiss();
            }
            core.finish(result);
        }));
    }

    pub(crate) async fn detach(&self) -> Result<(), String> {
        let command = if let Some(tty) = self.tty() {
            commands::detach(&tty)
        } else {
            self.shell_session().as_deref().and_then(commands::detach_session)
        };
        let command = command.ok_or("Not connected.")?;
        let lease = self.lease().ok_or("Not connected.")?;
        sessions::capture(lease.as_ref(), &command).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use cordis_plugin::testing::{Blank, FakeHost, FakeLease};
    use cordis_plugin::{Attachment, Tab};

    use super::*;
    use crate::fixtures::{info, opened};
    use crate::{Tmux, TmuxTab};

    /// A switch is shown as soon as the client is known to be this
    /// terminal's; one tmux refuses goes back to what the client shows.
    #[test]
    fn a_refused_switch_shows_the_session_the_client_still_has() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let (_, tab) = opened("lab", &host, Some(lease.clone()), Blank::shared());
        let tty = "/dev/ttys004";
        let chosen =
            Session { id: "$2".into(), name: "build".into(), attached: true, windows: vec![] };
        let switch = commands::switch_client(tty, "$2").unwrap();
        lease.respond(clients::LIST, "/dev/ttys004|$1\n");
        let leased: Arc<dyn Lease> = lease.clone();

        lease.fail(&switch, "can't find session: $2");
        let refused =
            cordis_plugin::testing::block_on(tab.core.open_on(&leased, tty, &chosen, None));
        assert_eq!(refused, Err("can't find session: $2".into()));
        assert_eq!(tab.core.shell_session().as_deref(), Some("$1"));

        let lease = FakeLease::new();
        lease.respond(clients::LIST, "/dev/ttys004|$1\n");
        let leased: Arc<dyn Lease> = lease.clone();
        let switched =
            cordis_plugin::testing::block_on(tab.core.open_on(&leased, tty, &chosen, None));
        assert_eq!(switched, Ok(()));
        assert_eq!(tab.core.shell_session().as_deref(), Some("$2"));
        assert_eq!(lease.commands(), [clients::LIST, switch.as_str()]);
    }

    /// The list shows the session chosen as the switch goes out, not after
    /// the server is read again, and the work's end redraws its controls.
    #[test]
    fn a_chosen_session_is_shown_as_the_switch_goes() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let (_, tab) = opened("lab", &host, Some(lease.clone()), Blank::shared());
        let tty = "/dev/ttys004";
        tab.core.set_sessions(vec![info("$1", "dev"), info("$2", "ops")]);
        tab.core.note_shell(Some(tty.into()), Some("$1".into()));
        lease.respond(clients::LIST, "/dev/ttys004|$1\n");
        let leased: Arc<dyn Lease> = lease.clone();
        let before = host.refreshed();
        let chosen = info("$2", "ops");
        let switched =
            cordis_plugin::testing::block_on(tab.core.open_on(&leased, tty, &chosen, None));
        assert_eq!(switched, Ok(()));
        assert!(host.refreshed() > before, "the list was asked to show it");
        let switch = commands::switch_client(tty, "$2").unwrap();
        assert_eq!(lease.commands(), [clients::LIST, switch.as_str()], "one switch, no window");
        let before = host.refreshed();
        tab.core.finish(Ok(()));
        assert!(host.refreshed() > before, "the busy mark goes as the work ends");
    }

    /// A terminal that connects attaches its plugins with the lease in hand:
    /// the list is read then, not when the panel is first shown.
    #[test]
    fn a_tab_opened_on_a_connection_reads_the_list_at_once() {
        let host = Arc::new(FakeHost::default());
        let plugin = Tmux::default();
        let open = |lease: Option<Arc<dyn Lease>>| {
            plugin.open(Tab {
                host_id: "lab".into(),
                host_label: "lab".into(),
                lease,
                host: host.clone(),
                surface: Blank::shared(),
                files: None,
            })
        };
        let connected = open(Some(FakeLease::new()));
        assert!(connected.core.busy());
        assert!(!connected.core.showing());
        let unconnected = open(None);
        assert!(!unconnected.core.busy());
        assert_eq!(unconnected.core.lock().error, None);
    }

    #[test]
    fn choosing_a_session_on_another_tab_does_not_take_this_terminal() {
        let host = Arc::new(FakeHost::default());
        let plugin = Tmux::default();
        let first_surface = Blank::shared();
        let first = plugin.open(Tab {
            host_id: "lab".into(),
            host_label: "lab".into(),
            lease: None,
            host: host.clone(),
            surface: first_surface.clone(),
            files: None,
        });
        let second_surface = Blank::shared();
        let second = plugin.open(Tab {
            host_id: "lab".into(),
            host_label: "lab".into(),
            lease: None,
            host: host.clone(),
            surface: second_surface.clone(),
            files: None,
        });
        first.core.set_shell("$1");
        second.core.choose(info("$1", "dev"), None);
        assert!(first_surface.focused.load(Ordering::SeqCst));
        assert!(!second_surface.dismissed.load(Ordering::SeqCst), "the inspector stays open");
        assert!(!second_surface.focused.load(Ordering::SeqCst));
        assert_eq!(first.core.shell_session().as_deref(), Some("$1"));
        assert!(second.core.lock().error.is_none());
        assert!(!second.core.busy());
    }

    #[test]
    fn every_server_has_a_dollar_zero_and_another_hosts_is_not_this_one() {
        let host = Arc::new(FakeHost::default());
        let plugin = Tmux::default();
        let local = plugin.open(Tab {
            host_id: "local".into(),
            host_label: "local".into(),
            lease: None,
            host: host.clone(),
            surface: Blank::shared(),
            files: None,
        });
        let remote_surface = Blank::shared();
        let remote = plugin.open(Tab {
            host_id: "remote".into(),
            host_label: "remote".into(),
            lease: None,
            host: host.clone(),
            surface: remote_surface.clone(),
            files: None,
        });
        local.core.set_shell("$0");
        remote.core.choose(info("$0", "main"), None);
        assert!(!remote_surface.focused.load(Ordering::SeqCst));
        assert_eq!(local.core.shell_session().as_deref(), Some("$0"));
        assert_eq!(remote.core.lock().error.as_deref(), Some("Not connected."));
        assert!(remote.core.shell_session().is_none());
    }

    /// A terminal with no name beside another client may be that client —
    /// with Claude Code or an editor running in it. Nothing is typed.
    #[test]
    fn an_unnamed_shell_beside_another_client_is_not_typed_into() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        lease.respond(clients::LIST, "/dev/pts/2|$2\n");
        let surface = Blank::shared();
        let (_, tab) = opened("lab", &host, Some(lease), surface.clone());
        let result =
            cordis_plugin::testing::block_on(tab.core.open_session(info("$1", "dev"), Some(3)));
        assert_eq!(result, Err(NO_NAME.into()));
        assert!(surface.lines.lock().unwrap().is_empty());
    }

    /// An agent started straight from a remote shell: tmux has no client,
    /// and the shell has no name to ask about. Nothing is typed into it.
    #[test]
    fn an_unnamed_remote_shell_is_not_typed_into_even_beside_an_idle_server() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        lease.respond(clients::LIST, "");
        let surface = Blank::shared();
        let (_, tab) = opened("lab", &host, Some(lease), surface.clone());
        let result =
            cordis_plugin::testing::block_on(tab.core.open_session(info("$1", "dev"), None));
        assert_eq!(result, Err(NO_NAME.into()));
        assert!(surface.lines.lock().unwrap().is_empty());
    }

    /// A named remote shell is typed into when its own tty says the shell
    /// is in front, and left alone when it says otherwise or says nothing:
    /// the name may be one this terminal no longer has.
    #[test]
    fn a_remote_shell_is_typed_into_only_when_its_prompt_is_seen() {
        let ask = crate::foreground::command("/dev/pts/5").unwrap();
        for (listing, expected) in [
            ("1001 1001 Ss+\n", Ok(())),
            ("1001 1200 Ss\n1200 1200 Sl+\n", Err(PROGRAM_IN_FRONT.to_owned())),
            ("", Err(NO_PROMPT.to_owned())),
        ] {
            let host = Arc::new(FakeHost::default());
            let lease = FakeLease::new();
            lease.respond(clients::LIST, "/dev/pts/9|$2\n");
            lease.respond(&ask, listing);
            let surface = Blank::shared();
            *surface.tty.lock().unwrap() = Some("/dev/pts/5".into());
            let (_, tab) = opened("lab", &host, Some(lease), surface.clone());
            let result =
                cordis_plugin::testing::block_on(tab.core.open_session(info("$1", "dev"), None));
            assert_eq!(result, expected, "{listing:?}");
            assert_eq!(surface.lines.lock().unwrap().len(), usize::from(expected.is_ok()));
        }
    }

    /// No client anywhere, or no server: the unnamed local shell at its
    /// prompt is the only terminal there is, and the attach is typed.
    #[test]
    fn an_unnamed_shell_on_an_idle_server_attaches_at_once() {
        for listing in ["", "no server running on /tmp/tmux-1000/default"] {
            let host = Arc::new(FakeHost::default());
            let lease = FakeLease::new();
            lease.respond(clients::LIST, listing);
            let surface = Blank::at_prompt();
            let (_, tab) = opened("lab", &host, Some(lease), surface.clone());
            let result =
                cordis_plugin::testing::block_on(tab.core.open_session(info("$1", "dev"), Some(3)));
            assert_eq!(result, Ok(()), "{listing:?}");
            assert_eq!(
                *surface.lines.lock().unwrap(),
                ["tmux attach-session -t 'dev' \\; select-window -t @3"]
            );
        }
    }

    /// A named shell that is not a client, with a program in front of it:
    /// the program would read the attach, so nothing is typed.
    #[test]
    fn a_program_in_front_of_the_shell_is_never_typed_into() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        lease.respond(clients::LIST, "/dev/ttys009|$2\n");
        let surface = Blank::shared();
        *surface.tty.lock().unwrap() = Some("/dev/ttys004".into());
        *surface.waits.lock().unwrap() = Some(false);
        let (_, tab) = opened("lab", &host, Some(lease), surface.clone());
        let result =
            cordis_plugin::testing::block_on(tab.core.open_session(info("$1", "dev"), None));
        assert_eq!(result, Err(PROGRAM_IN_FRONT.into()));
        assert!(surface.lines.lock().unwrap().is_empty());
    }

    /// Claude Code started straight from the tab's shell, outside tmux: the
    /// chosen session opens in a new tab beside it, which attaches at its
    /// own prompt on its first read. Nothing is typed into the agent.
    #[test]
    fn a_session_chosen_over_a_program_opens_in_a_new_tab() {
        let host = Arc::new(FakeHost::default());
        let lease = redialled();
        lease.respond(clients::LIST, "");
        let surface = Blank::shared();
        *surface.tty.lock().unwrap() = Some("/dev/pts/200".into());
        *surface.waits.lock().unwrap() = Some(false);
        let (plugin, tab) = opened("lab", &host, Some(lease.clone()), surface.clone());
        let result =
            cordis_plugin::testing::block_on(tab.core.open_chosen(info("$1", "dev"), None));
        assert_eq!(result, Ok(()));
        assert!(surface.lines.lock().unwrap().is_empty(), "the agent reads nothing");
        assert_eq!(surface.new_shells.load(Ordering::SeqCst), 1);

        let beside = Blank::at_prompt();
        let new = plugin.open(Tab {
            host_id: "lab".into(),
            host_label: "lab".into(),
            lease: Some(lease.clone()),
            host: host.clone(),
            surface: beside.clone(),
            files: None,
        });
        assert_eq!(cordis_plugin::testing::block_on(new.core.sync(lease.clone())), Ok(()));
        assert_eq!(*beside.lines.lock().unwrap(), ["tmux attach-session -t 'dev'"]);

        // Once: the next tab on the host is a plain shell.
        let later = Blank::at_prompt();
        let plain = plugin.open(Tab {
            host_id: "lab".into(),
            host_label: "lab".into(),
            lease: Some(lease.clone()),
            host: host.clone(),
            surface: later.clone(),
            files: None,
        });
        assert_eq!(cordis_plugin::testing::block_on(plain.core.sync(lease)), Ok(()));
        assert!(later.lines.lock().unwrap().is_empty());
    }

    /// Claude Code inside tmux: the tab's own terminal is a client, so the
    /// session is switched, and nothing is typed into what runs there.
    #[test]
    fn a_client_running_a_program_is_switched_not_typed_into() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        lease.respond(clients::LIST, "/dev/pts/5|$2\n");
        let surface = Blank::shared();
        *surface.tty.lock().unwrap() = Some("/dev/pts/5".into());
        *surface.waits.lock().unwrap() = Some(false);
        let (_, tab) = opened("lab", &host, Some(lease.clone()), surface.clone());
        let result =
            cordis_plugin::testing::block_on(tab.core.open_session(info("$1", "dev"), None));
        assert_eq!(result, Ok(()));
        assert!(surface.lines.lock().unwrap().is_empty());
        assert!(lease.commands().iter().any(|command| command.contains("switch-client")));
    }

    /// The lease the terminal redials on: tmux still lists `dev` as `$1`,
    /// with no client, so the attach is typed at the new shell's prompt.
    fn redialled() -> Arc<FakeLease> {
        let lease = FakeLease::with(2, "");
        lease.respond(sessions::LIST_SESSIONS, "$1|0|dev\n$2|0|ops\n");
        lease
    }

    fn dropped_from_dev(plugin: &Tmux, host: &Arc<FakeHost>, surface: Arc<Blank>) -> TmuxTab {
        let lease: Arc<dyn Lease> = FakeLease::new();
        let mut tab = plugin.open(Tab {
            host_id: "lab".into(),
            host_label: "lab".into(),
            lease: Some(lease),
            host: host.clone(),
            surface,
            files: None,
        });
        tab.core.set_sessions(vec![info("$1", "dev"), info("$2", "ops")]);
        tab.core.note_shell(Some("/dev/pts/1".into()), Some("$1".into()));
        tab.connection_changed(None);
        assert!(tab.core.shell_session().is_none());
        tab
    }

    #[test]
    fn a_redialled_terminal_comes_back_to_the_session_it_showed() {
        let host = Arc::new(FakeHost::default());
        let surface = Blank::at_prompt();
        let mut tab = dropped_from_dev(&Tmux::default(), &host, surface.clone());
        let lease = redialled();
        tab.connection_changed(Some(lease.clone()));
        assert_eq!(cordis_plugin::testing::block_on(tab.core.sync(lease.clone())), Ok(()));
        assert_eq!(*surface.lines.lock().unwrap(), ["tmux attach-session -t 'dev'"]);
        // Once: the next read leaves the shell alone.
        tab.core.forget_shell();
        assert_eq!(cordis_plugin::testing::block_on(tab.core.sync(lease)), Ok(()));
        assert_eq!(surface.lines.lock().unwrap().len(), 1);
    }

    /// A running server is told once a connection to pass images through,
    /// so Codex and other Kitty-graphics programs draw inside tmux.
    #[test]
    fn a_running_server_passes_images_through_once_a_connection() {
        let host = Arc::new(FakeHost::default());
        let lease = redialled();
        let (_, tab) = crate::fixtures::opened("lab", &host, Some(lease.clone()), Blank::shared());
        let passes =
            || lease.commands().iter().filter(|command| *command == sessions::PASS_IMAGES).count();
        for _ in 0..2 {
            let _ = cordis_plugin::testing::block_on(tab.core.reload(lease.clone()));
        }
        assert_eq!(passes(), 1);
        // A server that went away forgets it; the one started next is told again.
        lease.respond(sessions::LIST_SESSIONS, "");
        let _ = cordis_plugin::testing::block_on(tab.core.reload(lease.clone()));
        lease.respond(sessions::LIST_SESSIONS, "$1|0|dev\n");
        let _ = cordis_plugin::testing::block_on(tab.core.reload(lease.clone()));
        assert_eq!(passes(), 2);
    }

    #[test]
    fn a_session_that_ended_or_another_tab_took_is_not_come_back_to() {
        let host = Arc::new(FakeHost::default());
        let surface = Blank::at_prompt();
        let plugin = Tmux::default();
        let mut tab = dropped_from_dev(&plugin, &host, surface.clone());
        let lease = redialled();
        lease.respond(sessions::LIST_SESSIONS, "$1|0|renamed\n");
        tab.connection_changed(Some(lease.clone()));
        assert_eq!(cordis_plugin::testing::block_on(tab.core.sync(lease)), Ok(()));
        assert!(surface.lines.lock().unwrap().is_empty());

        let surface = Blank::at_prompt();
        let mut tab = dropped_from_dev(&plugin, &host, surface.clone());
        let other = plugin.open(Tab {
            host_id: "lab".into(),
            host_label: "lab".into(),
            lease: None,
            host: host.clone(),
            surface: Blank::at_prompt(),
            files: None,
        });
        other.core.set_shell("$1");
        let lease = redialled();
        tab.connection_changed(Some(lease.clone()));
        assert_eq!(cordis_plugin::testing::block_on(tab.core.sync(lease)), Ok(()));
        assert!(surface.lines.lock().unwrap().is_empty());
    }

    #[test]
    fn a_shell_detached_before_the_drop_stays_a_shell() {
        let host = Arc::new(FakeHost::default());
        let surface = Blank::at_prompt();
        let (_, mut tab) = opened("lab", &host, Some(FakeLease::new()), surface.clone());
        tab.core.set_sessions(vec![info("$1", "dev")]);
        tab.connection_changed(None);
        let lease = redialled();
        tab.connection_changed(Some(lease.clone()));
        assert_eq!(cordis_plugin::testing::block_on(tab.core.sync(lease)), Ok(()));
        assert!(surface.lines.lock().unwrap().is_empty());
    }

    #[test]
    fn a_restored_tab_comes_back_to_its_session_on_the_first_read() {
        let host = Arc::new(FakeHost::default());
        let surface = Blank::at_prompt();
        let lease = redialled();
        let (_, mut tab) = opened("lab", &host, Some(lease.clone()), surface.clone());
        tab.restore_state(br#"{"sessionID":"$2","sessionName":"ops"}"#);
        tab.core.finish(Ok(()));
        assert_eq!(cordis_plugin::testing::block_on(tab.core.sync(lease)), Ok(()));
        assert_eq!(*surface.lines.lock().unwrap(), ["tmux attach-session -t 'ops'"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_checkpoint_keeps_the_tmux_target_while_a_restore_is_in_flight() {
        use cordis_plugin::{BoxFuture, Forwarded, Output};
        use std::future::{Future, poll_fn};
        use std::pin::pin;
        use std::task::{Context, Poll, Waker};

        struct YieldOnList(Arc<FakeLease>);

        impl Lease for YieldOnList {
            fn id(&self) -> u64 {
                self.0.id()
            }

            fn execute(&self, command: String) -> BoxFuture<Result<Output, String>> {
                if command != sessions::LIST_SESSIONS {
                    return self.0.execute(command);
                }
                Box::pin(async move {
                    let mut first_poll = true;
                    poll_fn(|cx| {
                        if std::mem::take(&mut first_poll) {
                            cx.waker().wake_by_ref();
                            Poll::Pending
                        } else {
                            Poll::Ready(())
                        }
                    })
                    .await;
                    Err("Connection lost while listing sessions".into())
                })
            }

            fn forward(&self, port: u16) -> BoxFuture<Result<Forwarded, String>> {
                self.0.forward(port)
            }

            fn stop(&self, port: u16) {
                self.0.stop(port);
            }
        }

        let host = Arc::new(FakeHost::default());
        let lease = redialled();
        lease.respond(sessions::LIST_SESSIONS, "$1|0|another session\n");
        let (_, mut tab) = opened("lab", &host, Some(lease.clone()), Blank::at_prompt());
        tab.restore_state(br#"{"sessionID":"$2","sessionName":"ops"}"#);
        let saved = tab.saved_state().expect("the pending attachment can be saved");
        let mut sync = pin!(tab.core.sync(Arc::new(YieldOnList(lease.clone()))));
        assert!(sync.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
        assert!(tab.core.lock().resume.is_none());
        assert_eq!(
            tab.saved_state().as_ref(),
            Some(&saved),
            "the checkpoint includes the in-flight target"
        );
        assert!(cordis_plugin::testing::block_on(sync).is_err());
        assert_eq!(tab.saved_state(), Some(saved), "the target survives a failed read");
        assert_eq!(cordis_plugin::testing::block_on(tab.core.sync(lease)), Ok(()));
        assert!(
            tab.saved_state().is_none(),
            "a session that has ended is removed from the checkpoint"
        );
    }

    #[test]
    fn a_pane_target_is_claimed_by_its_own_session_on_its_own_host() {
        let host = Arc::new(FakeHost::default());
        let lease = FakeLease::new();
        let (plugin, owner) = opened("lab", &host, Some(lease.clone()), Blank::at_prompt());
        owner.core.note_shell(Some("/dev/ttys001".into()), Some("$2".into()));
        let (_, panes) = clients::watch("p|/dev/pts/7|$2|@4|%9\n");
        plugin.shared.lock().panes.insert("lab".into(), panes);
        let shell = plugin.open(Tab {
            host_id: "lab".into(),
            host_label: "lab".into(),
            lease: Some(lease.clone()),
            host: host.clone(),
            surface: Blank::at_prompt(),
            files: None,
        });
        let other = plugin.open(Tab {
            host_id: "elsewhere".into(),
            host_label: "other".into(),
            lease: Some(lease),
            host,
            surface: Blank::at_prompt(),
            files: None,
        });
        assert_eq!(owner.shown_terminals(), ["pts/7"]);
        assert!(!other.claim_terminal("pts/7"));
        assert!(!shell.claim_terminal("pts/7"));
        assert!(owner.claim_terminal("pts/7"));
    }

    /// An agent started straight from the shell, outside tmux: the tab is not
    /// the terminal wanted, and cannot become it.
    #[test]
    fn a_tab_with_a_program_in_front_claims_no_other_terminal() {
        let host = Arc::new(FakeHost::default());
        for (waits, claims) in [(Some(false), false), (Some(true), true), (None, true)] {
            let surface = Blank::at_prompt();
            *surface.waits.lock().unwrap() = waits;
            let (plugin, tab) = opened("lab", &host, Some(FakeLease::new()), surface);
            let (_, panes) = clients::watch("p|/dev/pts/7|$2|@4|%9\n");
            plugin.shared.lock().panes.insert("lab".into(), panes);
            assert_eq!(tab.claim_terminal("pts/7"), claims, "{waits:?}");
        }
    }
}
