//! The terminal a plugin writes to, and the queue its keys and lines wait in.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use cordis_core::terminal::{Input, Key, Modifiers, Scroll};
use cordis_core::{Connection, Forwards, MouseTracking, TerminalSession};
use cordis_desktop_core::split::PaneId;
use cordis_desktop_core::sync::lock;
use cordis_desktop_core::working_directory;
use cordis_plugin::{BoxFuture, Forwarded, Lease, Output, Surface};
use gpui::{AsyncWindowContext, WeakEntity};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{Notify, oneshot, watch};

use super::host::{PluginTasks, request_active};
use super::requests::Request;
use crate::workspace::Desktop;

/// One key, or a whole line, waiting to be typed into a terminal.
pub(super) enum Job {
    Send {
        pane: PaneId,
        input: Input,
    },
    /// Not typed while a program is in front of the shell.
    Line {
        pane: PaneId,
        line: String,
    },
}

pub(super) struct InputState {
    pub(super) queue: VecDeque<Job>,
    processing: bool,
}

/// Keys and lines for every terminal, in the order they were asked for.
pub(super) struct InputSeq {
    state: Mutex<InputState>,
    pub(super) wake: Notify,
}

impl InputSeq {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(InputState { queue: VecDeque::new(), processing: false }),
            wake: Notify::new(),
        })
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, InputState> {
        lock(&self.state)
    }

    /// The guard is held across the send, so a line cannot slip in ahead of it.
    /// `None` when a job is already waiting, or the shell is showing history.
    pub(super) fn try_fast(&self, waits: bool) -> Option<MutexGuard<'_, InputState>> {
        let state = self.lock();
        if waits || state.processing || !state.queue.is_empty() { None } else { Some(state) }
    }

    pub(super) fn enqueue(&self, job: Job) {
        let mut state = self.lock();
        state.queue.push_back(job);
        if !state.processing {
            state.processing = true;
            self.wake.notify_one();
        }
    }

    /// The next job in line. `None` when the queue is empty, which ends this run.
    pub(super) fn next_job(&self) -> Option<Job> {
        let mut state = self.lock();
        let job = state.queue.pop_front();
        if job.is_none() {
            state.processing = false;
        }
        job
    }
}

/// The terminal a plugin writes to: the session it is attached to.
pub(super) struct SessionSurface {
    pub(super) pane: PaneId,
    pub(super) plugin: String,
    pub(super) session: watch::Receiver<Option<Arc<TerminalSession>>>,
    pub(super) requests: UnboundedSender<Request>,
    pub(super) input: Arc<InputSeq>,
    /// Remote shells' ttys, shared by every plugin's surface.
    pub(super) ttys: Arc<super::shell_tty::ShellTtys>,
    /// The activation this surface was handed to. Retired, it asks for nothing.
    pub(super) tasks: Arc<Mutex<PluginTasks>>,
}

impl SessionSurface {
    fn request(&self, request: Request) -> bool {
        request_active(&self.tasks, &self.requests, request)
    }
}

impl Surface for SessionSurface {
    /// A local shell names its pty. A remote one is looked up on its
    /// connection; until that answers, there is no name.
    fn tty(&self) -> Option<String> {
        let session = self.session.borrow().clone()?;
        if let Some(name) = session.terminal_name() {
            return Some(name.to_owned());
        }
        if session.local_process_id().is_some() {
            return None;
        }
        session.connection()?;
        match self.ttys.ask(self.pane, session.id()) {
            super::shell_tty::Ask::Known(tty) => Some(tty),
            super::shell_tty::Ask::Look => {
                if !self.request(Request::FindShellTty(self.pane)) {
                    self.ttys.forget(self.pane);
                }
                None
            }
            super::shell_tty::Ask::Wait => None,
        }
    }

    fn directory(&self) -> Option<String> {
        shell_directory(self.session.borrow().as_deref()?)
    }

    /// The pane tmux shows, when an attachment knows it; otherwise where
    /// the shell, or the program in front of it, is working.
    fn working_directory(&self) -> BoxFuture<Option<String>> {
        let Some(session) = self.session.borrow().clone() else {
            return Box::pin(async { None });
        };
        // Asks for a remote shell's tty when it is not known yet.
        let _ = self.tty();
        let (reply, attached) = oneshot::channel();
        // Not sent, the reply is dropped and the shell answers.
        let _ = self.request(Request::AttachedDirectory { pane: self.pane, reply });
        let shell = terminal_directory(session, Arc::clone(&self.ttys), self.pane);
        Box::pin(async move {
            if let Ok(Some(attached)) = attached.await
                && let Some(directory) = attached.await
            {
                return Some(directory);
            }
            shell.await
        })
    }

    fn mouse(&self) -> bool {
        self.session
            .borrow()
            .as_ref()
            .is_some_and(|session| session.frame().mouse != MouseTracking::Off)
    }

    fn reconnect(&self) -> BoxFuture<bool> {
        let (reply, answer) = oneshot::channel();
        self.request(Request::Reconnect { pane: self.pane, plugin: self.plugin.clone(), reply });
        Box::pin(async move { answer.await.unwrap_or(false) })
    }

    fn run_line(&self, line: &str) {
        if !lock(&self.tasks).stopped {
            self.input.enqueue(Job::Line { pane: self.pane, line: line.to_owned() });
        }
    }

    fn paste(&self, text: &str) {
        if !lock(&self.tasks).stopped {
            let input = Input::Paste(text.to_owned());
            self.input.enqueue(Job::Send { pane: self.pane, input });
        }
    }

    fn paste_paths(&self, paths: &[String]) {
        use cordis_desktop_core::dropped;
        let text = self.session.borrow().as_ref().map_or_else(
            || dropped::words(paths, false),
            |session| dropped::words_for_session(paths, session),
        );
        self.paste(&text);
    }

    fn new_shell(&self) {
        self.request(Request::NewShell(self.pane));
    }

    fn shell_waits(&self) -> Option<bool> {
        crate::platform::shell_waits(self.session.borrow().as_ref()?.local_process_id())
    }

    fn rename(&self, name: &str) {
        self.request(Request::Rename { pane: self.pane, name: name.to_owned() });
    }

    fn report_wheel(&self, lines: i32, column: u16, row: u16) {
        let Some(session) = self.session.borrow().clone() else { return };
        if let Err(error) = cordis_view::report_wheel(&session, lines, column, row) {
            eprintln!("cordis-desktop: wheel: {error}");
        }
    }

    fn scroll_history(&self, lines: i32) {
        if let Some(session) = self.session.borrow().as_ref() {
            session.scroll(Scroll::Lines(lines));
        }
    }

    fn focus(&self) {
        self.request(Request::Focus(self.pane));
    }

    fn link_note(&self, note: &str) {
        self.request(Request::LinkNote { pane: self.pane, note: note.to_owned() });
    }

    fn show(&self) {
        self.request(Request::Show { plugin: self.plugin.clone() });
    }

    fn dismiss(&self) {
        self.request(Request::Dismiss { plugin: self.plugin.clone() });
    }
}

/// A terminal's session, as a plugin may use it: its lease, and the
/// forwards this plugin keeps on it — a later lease of the same session
/// is another table, so the plugin keeps the one it forwarded on.
struct SessionLease {
    connection: Connection,
    forwards: Arc<Forwards>,
}

impl Lease for SessionLease {
    fn id(&self) -> u64 {
        self.connection.lease_id()
    }

    fn execute(&self, command: String) -> BoxFuture<Result<Output, String>> {
        let connection = self.connection.clone();
        Box::pin(async move {
            let output = connection.execute(&command).await.map_err(|error| error.to_string())?;
            Ok(Output { status: output.status, stdout: output.stdout, stderr: output.stderr })
        })
    }

    fn execute_waiting(
        &self,
        command: String,
        longest: Duration,
    ) -> BoxFuture<Result<Output, String>> {
        let connection = self.connection.clone();
        Box::pin(async move {
            let output = connection
                .execute_within(&command, longest)
                .await
                .map_err(|error| error.to_string())?;
            Ok(Output { status: output.status, stdout: output.stdout, stderr: output.stderr })
        })
    }

    fn forward(&self, port: u16) -> BoxFuture<Result<Forwarded, String>> {
        let forwards = Arc::clone(&self.forwards);
        Box::pin(async move {
            let forwarded = forwards.forward(port).await.map_err(|error| error.to_string())?;
            Ok(Forwarded {
                local_port: forwarded.local_port,
                already_local: forwarded.already_local,
            })
        })
    }

    fn stop(&self, port: u16) {
        self.forwards.stop(port);
    }
}

pub(super) fn shell_directory(session: &TerminalSession) -> Option<String> {
    session.current_directory().or_else(|| session.working_directory())
}

/// How long a lookup waits for a remote shell's tty to be found.
const TTY_WAIT: Duration = Duration::from_secs(2);
/// How long the far side has to say where a terminal is working.
const LOOKUP: Duration = Duration::from_secs(3);

/// Where `session`'s terminal is working: the directory its shell reports,
/// or — a remote shell that reports none — where the program in front of
/// its tty is working, asked of the far side once the tty is found (the
/// caller asks for it). Runs on the plugins' runtime.
pub(super) async fn terminal_directory(
    session: Arc<TerminalSession>,
    ttys: Arc<super::shell_tty::ShellTtys>,
    pane: PaneId,
) -> Option<String> {
    if let Some(reported) = shell_directory(&session) {
        return Some(reported);
    }
    if session.local_process_id().is_some() {
        return None;
    }
    let connection = session.connection()?;
    let tty = match session.terminal_name() {
        Some(name) => name.to_owned(),
        None => {
            let waited = tokio::time::timeout(TTY_WAIT, async {
                loop {
                    if let Some(tty) = ttys.known(pane, session.id()) {
                        return tty;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            });
            waited.await.ok()?
        }
    };
    let command = working_directory::command(&tty)?;
    let output = tokio::time::timeout(LOOKUP, connection.execute(&command)).await.ok()?.ok()?;
    working_directory::parse(&String::from_utf8_lossy(&output.stdout))
}

pub(super) fn lease(session: &TerminalSession) -> Option<Arc<dyn Lease>> {
    let connection = session.connection()?;
    let forwards = Arc::new(Forwards::on(connection.clone()));
    Some(Arc::new(SessionLease { connection, forwards }))
}

/// Clears the prompt's draft, types `line` and presses Return.
pub(super) fn typed_line(line: &str) -> Vec<Input> {
    vec![control('e'), control('u'), Input::Paste(line.to_owned()), Input::key(Key::Enter)]
}

fn control(letter: char) -> Input {
    Input::chord(Key::Char(letter), Modifiers::control())
}

/// Whether `pane`'s input waits on an attachment. `false` when the window is gone.
pub(super) fn answer_waits(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    pane: PaneId,
    reply: oneshot::Sender<bool>,
) -> bool {
    match this.update_in(cx, |this, _, _| this.plugins.attachments.input_waits(pane)) {
        Ok(waits) => {
            let _ = reply.send(waits);
            true
        }
        Err(_) => {
            let _ = reply.send(false);
            false
        }
    }
}

/// What puts `pane` back at its prompt before a job is typed.
pub(super) fn answer_prepare(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    pane: PaneId,
    reply: oneshot::Sender<BoxFuture<()>>,
) -> bool {
    match this.update_in(cx, |this, _, _| this.plugins.attachments.restore(pane)) {
        Ok(future) => {
            let _ = reply.send(future);
            true
        }
        Err(_) => {
            let _ = reply.send(Box::pin(async {}));
            false
        }
    }
}

/// Types a job's inputs into `pane`'s session.
pub(super) fn answer_deliver(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    pane: PaneId,
    inputs: Vec<Input>,
    guarded: bool,
    done: oneshot::Sender<()>,
) -> bool {
    let updated = this.update_in(cx, |this, _, _| {
        if let Some(target) = this.terminals.live(pane) {
            // Asked again as it is typed: a program started since the
            // plugin asked would take the line as its own input.
            if guarded
                && crate::platform::shell_waits(target.session.local_process_id()) == Some(false)
            {
                eprintln!("cordis-desktop: a plugin's line was not typed: a program is in front");
                return;
            }
            for input in inputs {
                if let Err(error) = target.session.send(&input) {
                    eprintln!("cordis-desktop: input: {error}");
                }
            }
        }
    });
    let _ = done.send(());
    updated.is_ok()
}
