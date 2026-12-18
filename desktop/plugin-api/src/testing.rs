//! A host for a plugin's tests: storage in memory, work run on the spot.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use std::sync::Arc;

use crate::{BoxFuture, Forwarded, Host, Lease, MenuItem, Output, Surface};

mod shelf;

pub use shelf::FakeShelf;

/// Polls `future` until it is ready. For futures that finish without
/// waiting on anything outside the test — a fake lease's answers.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        std::thread::yield_now();
    }
}

#[derive(Default)]
pub struct FakeHost {
    pub kept: Mutex<HashMap<String, String>>,
    pub opened: Mutex<Vec<String>>,
    pub asked: Mutex<Vec<(String, String)>>,
    /// What [`Host::confirm`] answers. A plugin that ends something asks first.
    pub allow: std::sync::atomic::AtomicBool,
    pub refreshes: AtomicUsize,
    /// Spawned work is kept, not run: a poll loop would never return.
    pub spawned: AtomicUsize,
    pub notices: Mutex<Vec<crate::Notice>>,
    /// Questions with several verbs, and what [`Host::choose`] answers.
    pub choices: Mutex<Vec<(String, Vec<String>)>>,
    pub choice: Mutex<Option<usize>>,
    /// Menus shown, and what [`Host::menu`] answers.
    pub menus: Mutex<Vec<Vec<MenuItem>>>,
    pub menu_positions: Mutex<Vec<(f32, f32)>>,
    pub menu_choice: Mutex<Option<usize>>,
    /// What [`Host::choose_folder`] is answered with.
    pub folder: Mutex<Option<String>>,
    /// What [`Host::home_folder`] answers.
    pub home: Mutex<Option<String>>,
    /// Whether there is a previewer, and what it was asked to show.
    pub previewer: std::sync::atomic::AtomicBool,
    pub looked: Mutex<Vec<Vec<String>>>,
    pub copied: Mutex<Vec<String>>,
    /// Paths shown in the file manager; each is shown.
    pub revealed: Mutex<Vec<String>>,
    /// Text questions asked — title, verb, initial — and what
    /// [`Host::ask_text`] answers. `None` is Cancel.
    pub texts: Mutex<Vec<(String, String, String)>>,
    pub typed: Mutex<Option<String>>,
    /// What [`Host::set`] refuses, as the reason it gives. `None` keeps all.
    pub refuse: Mutex<Option<String>>,
    /// The addresses [`Host::network_allowed`] answers yes for.
    pub granted: Mutex<Vec<String>>,
    /// Notices sent to other devices, with the terminal each opens.
    pub device_notices: Mutex<Vec<(crate::Notification, Option<crate::TerminalTarget>)>>,
}

impl FakeHost {
    pub fn refreshed(&self) -> usize {
        self.refreshes.load(Ordering::SeqCst)
    }
}

impl Host for FakeHost {
    fn spawn(&self, _task: BoxFuture<()>) {
        self.spawned.fetch_add(1, Ordering::SeqCst);
    }

    fn sleep(&self, _duration: Duration) -> BoxFuture<()> {
        Box::pin(async {})
    }

    fn refresh(&self) {
        self.refreshes.fetch_add(1, Ordering::SeqCst);
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        self.opened.lock().unwrap().push(url.to_owned());
        Ok(())
    }

    fn get(&self, key: &str) -> Option<String> {
        self.kept.lock().unwrap().get(key).cloned()
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        if let Some(reason) = self.refuse.lock().unwrap().clone() {
            return Err(reason);
        }
        self.kept.lock().unwrap().insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    fn network_allowed(&self, url: &str) -> bool {
        self.granted.lock().unwrap().iter().any(|granted| granted == url)
    }

    fn confirm(&self, title: &str, verb: &str) -> BoxFuture<bool> {
        self.asked.lock().unwrap().push((title.to_owned(), verb.to_owned()));
        let yes = self.allow.load(std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move { yes })
    }

    fn notice(&self, notice: crate::Notice) {
        self.notices.lock().unwrap().push(notice);
    }

    fn notify_devices(
        &self,
        notice: crate::Notification,
        target: Option<crate::TerminalTarget>,
    ) -> BoxFuture<bool> {
        self.device_notices.lock().unwrap().push((notice, target));
        Box::pin(async { true })
    }

    fn choose(&self, title: &str, verbs: &[&str], _cancel: &str) -> BoxFuture<Option<usize>> {
        let verbs = verbs.iter().map(|verb| (*verb).to_owned()).collect();
        self.choices.lock().unwrap().push((title.to_owned(), verbs));
        let chosen = *self.choice.lock().unwrap();
        Box::pin(async move { chosen })
    }

    fn ask_text(&self, title: &str, verb: &str, initial: &str) -> BoxFuture<Option<String>> {
        let asked = (title.to_owned(), verb.to_owned(), initial.to_owned());
        self.texts.lock().unwrap().push(asked);
        let typed = self.typed.lock().unwrap().clone();
        Box::pin(async move { typed })
    }

    fn menu(&self, items: Vec<MenuItem>) -> BoxFuture<Option<usize>> {
        self.menus.lock().unwrap().push(items);
        let chosen = *self.menu_choice.lock().unwrap();
        Box::pin(async move { chosen })
    }

    fn menu_at(&self, x: f32, y: f32, items: Vec<MenuItem>) -> BoxFuture<Option<usize>> {
        self.menu_positions.lock().unwrap().push((x, y));
        self.menu(items)
    }

    fn choose_folder(&self, key: &str) {
        if let Some(folder) = self.folder.lock().unwrap().clone() {
            // A refusal keeps what was there, as the host's does.
            let _ = self.set(key, &folder);
        }
    }

    fn home_folder(&self) -> Option<String> {
        self.home.lock().unwrap().clone()
    }

    fn can_quick_look(&self) -> bool {
        self.previewer.load(Ordering::SeqCst)
    }

    fn quick_look(&self, paths: Vec<String>) -> BoxFuture<bool> {
        let shown = self.previewer.load(Ordering::SeqCst) && !paths.is_empty();
        self.looked.lock().unwrap().push(paths);
        Box::pin(async move { shown })
    }

    fn copy_text(&self, text: String) {
        self.copied.lock().unwrap().push(text);
    }

    fn reveal_file(&self, path: String) -> BoxFuture<bool> {
        self.revealed.lock().unwrap().push(path);
        Box::pin(async { true })
    }
}

/// A terminal that records what a plugin asked of it.
#[derive(Default)]
pub struct Blank {
    pub tty: Mutex<Option<String>>,
    pub directory: Mutex<Option<String>>,
    /// What [`Surface::working_directory`] finds when no directory was
    /// reported, as asking the far side does.
    pub looked_up: Mutex<Option<String>>,
    pub mouse: std::sync::atomic::AtomicBool,
    pub reconnects: std::sync::atomic::AtomicBool,
    pub lines: Mutex<Vec<String>>,
    pub focused: std::sync::atomic::AtomicBool,
    pub shown: std::sync::atomic::AtomicBool,
    pub dismissed: std::sync::atomic::AtomicBool,
    pub scrolled: Mutex<Vec<i32>>,
    pub reported: Mutex<Vec<(i32, u16, u16)>>,
    pub pasted: Mutex<Vec<String>>,
    /// How many shells were opened beside this one, and the names it was given.
    pub new_shells: AtomicUsize,
    pub renamed: Mutex<Vec<String>>,
    /// What [`Surface::link_note`] said, in order.
    pub noted: Mutex<Vec<String>>,
    /// What [`Surface::shell_waits`] answers: `None`, as on a remote shell,
    /// until a test says.
    pub waits: Mutex<Option<bool>>,
}

impl Blank {
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// A terminal whose shell waits at its prompt, as a local one at rest.
    pub fn at_prompt() -> Arc<Self> {
        let blank = Self::default();
        *blank.waits.lock().unwrap() = Some(true);
        Arc::new(blank)
    }
}

impl Surface for Blank {
    fn tty(&self) -> Option<String> {
        self.tty.lock().unwrap().clone()
    }

    fn directory(&self) -> Option<String> {
        self.directory.lock().unwrap().clone()
    }

    fn working_directory(&self) -> BoxFuture<Option<String>> {
        let found = self.directory().or_else(|| self.looked_up.lock().unwrap().clone());
        Box::pin(async move { found })
    }

    fn mouse(&self) -> bool {
        self.mouse.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn reconnect(&self) -> BoxFuture<bool> {
        let connected = self.reconnects.load(std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move { connected })
    }

    fn run_line(&self, line: &str) {
        self.lines.lock().unwrap().push(line.to_owned());
    }

    fn paste(&self, text: &str) {
        self.pasted.lock().unwrap().push(text.to_owned());
    }

    fn new_shell(&self) {
        self.new_shells.fetch_add(1, Ordering::SeqCst);
    }

    fn shell_waits(&self) -> Option<bool> {
        *self.waits.lock().unwrap()
    }

    fn rename(&self, name: &str) {
        self.renamed.lock().unwrap().push(name.to_owned());
    }

    fn link_note(&self, note: &str) {
        self.noted.lock().unwrap().push(note.to_owned());
    }

    fn report_wheel(&self, lines: i32, column: u16, row: u16) {
        self.reported.lock().unwrap().push((lines, column, row));
    }

    fn scroll_history(&self, lines: i32) {
        self.scrolled.lock().unwrap().push(lines);
    }

    fn focus(&self) {
        self.focused.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn show(&self) {
        self.shown.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn dismiss(&self) {
        self.dismissed.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A connection whose answers are scripted. A command told its answer
/// (`respond`) gets it; any other gets what the lease last `say`s. Every
/// command, forward and stop is recorded, and a forward succeeds on the
/// port it asked for.
#[derive(Default)]
pub struct FakeLease {
    id: u64,
    text: Mutex<String>,
    responses: Mutex<HashMap<String, String>>,
    /// Commands that exit 1, saying this on stderr.
    failures: Mutex<HashMap<String, String>>,
    commands: Mutex<Vec<String>>,
    forwards: Mutex<Vec<u16>>,
    stops: Mutex<Vec<u16>>,
}

impl FakeLease {
    /// Lease 1, answering every command with nothing.
    pub fn new() -> Arc<Self> {
        Self::with(1, "")
    }

    /// Lease `id`, answering every command with `text`.
    pub fn with(id: u64, text: &str) -> Arc<Self> {
        let lease = Self { id, ..Self::default() };
        lease.say(text);
        Arc::new(lease)
    }

    /// What any command not told its own answer is answered with from now on.
    pub fn say(&self, text: &str) {
        *self.text.lock().unwrap() = text.to_owned();
    }

    /// What `command` is answered with from now on.
    pub fn respond(&self, command: &str, text: &str) {
        self.responses.lock().unwrap().insert(command.to_owned(), text.to_owned());
    }

    /// `command` fails from now on: status 1, `said` on stderr.
    pub fn fail(&self, command: &str, said: &str) {
        self.failures.lock().unwrap().insert(command.to_owned(), said.to_owned());
    }

    pub fn commands(&self) -> Vec<String> {
        self.commands.lock().unwrap().clone()
    }

    pub fn forwards(&self) -> Vec<u16> {
        self.forwards.lock().unwrap().clone()
    }

    pub fn stops(&self) -> Vec<u16> {
        self.stops.lock().unwrap().clone()
    }
}

impl Lease for FakeLease {
    fn id(&self) -> u64 {
        self.id
    }

    fn execute(&self, command: String) -> BoxFuture<Result<Output, String>> {
        let failure = self.failures.lock().unwrap().get(&command).cloned();
        let response = self.responses.lock().unwrap().get(&command).cloned();
        let stdout = response.unwrap_or_else(|| self.text.lock().unwrap().clone()).into_bytes();
        self.commands.lock().unwrap().push(command);
        let output = match failure {
            Some(said) => Output { status: Some(1), stdout: Vec::new(), stderr: said.into_bytes() },
            None => Output { status: Some(0), stdout, stderr: Vec::new() },
        };
        Box::pin(async move { Ok(output) })
    }

    fn forward(&self, port: u16) -> BoxFuture<Result<Forwarded, String>> {
        self.forwards.lock().unwrap().push(port);
        Box::pin(async move { Ok(Forwarded { local_port: port, already_local: false }) })
    }

    fn stop(&self, port: u16) {
        self.stops.lock().unwrap().push(port);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scripted_lease_answers_and_records() {
        let lease = FakeLease::with(7, "default");
        lease.respond("ls", "listed");
        let run = |command: &str| block_on(lease.execute(command.to_owned())).unwrap().stdout;
        assert_eq!(run("ls"), b"listed");
        assert_eq!(run("pwd"), b"default");
        lease.say("");
        assert_eq!(run("pwd"), b"");
        assert_eq!(lease.commands(), ["ls", "pwd", "pwd"]);
        assert_eq!(block_on(lease.forward(8000)).unwrap().local_port, 8000);
        lease.stop(8000);
        assert_eq!((lease.id(), lease.forwards(), lease.stops()), (7, vec![8000], vec![8000]));
    }

    #[test]
    fn a_text_question_a_new_shell_and_a_name_are_recorded() {
        let host = FakeHost::default();
        assert_eq!(block_on(host.ask_text("Rename", "Rename", "dev")), None);
        *host.typed.lock().unwrap() = Some("ops".into());
        assert_eq!(block_on(host.ask_text("Rename", "Rename", "dev")).as_deref(), Some("ops"));
        assert_eq!(host.texts.lock().unwrap()[0], ("Rename".into(), "Rename".into(), "dev".into()));
        let surface = Blank::default();
        surface.new_shell();
        surface.rename("logs");
        assert_eq!(surface.new_shells.load(Ordering::SeqCst), 1);
        assert_eq!(surface.renamed.lock().unwrap().as_slice(), ["logs"]);
    }
}
