//! One plugin's view of the host, and the work of one activation.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cordis_desktop_core::dialog::{Action, Dialog, Field, FieldKind, Reply, Role};
use cordis_desktop_core::plugins::Store;
use cordis_desktop_core::sync::lock;
use cordis_plugin::{
    BoxFuture, FocusRequest, Focused, Host, MenuItem, Notice, Notification, TerminalTarget,
};
use gpui::{AsyncWindowContext, WeakEntity};
use tokio::runtime::Handle;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

use super::requests::Request;
use crate::platform;
use crate::workspace::Desktop;

/// One plugin's view of the host: its own storage, the shared runtime.
pub(super) struct DesktopHost {
    pub(super) plugin: String,
    pub(super) runtime: Handle,
    pub(super) store: Arc<Mutex<Store>>,
    pub(super) requests: UnboundedSender<Request>,
    pub(super) tasks: Arc<Mutex<PluginTasks>>,
}

/// One activation's tasks. A retired host cannot start work after reactivation.
#[derive(Default)]
pub(super) struct PluginTasks {
    pub(super) stopped: bool,
    /// A question from this plugin is on screen. It asks one at a time.
    pub(super) asking: bool,
    pub(super) running: Vec<tokio::task::AbortHandle>,
}

impl PluginTasks {
    fn spawn<T: Send + 'static>(
        &mut self,
        runtime: &Handle,
        task: BoxFuture<T>,
    ) -> Option<tokio::task::JoinHandle<T>> {
        if self.stopped {
            return None;
        }
        self.running.retain(|task| !task.is_finished());
        let task = runtime.spawn(task);
        self.running.push(task.abort_handle());
        Some(task)
    }

    pub(super) fn stop(&mut self) {
        self.stopped = true;
        for task in self.running.drain(..) {
            task.abort();
        }
    }
}

impl Drop for PluginTasks {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Sends `request` for an activation that has not been retired.
pub(super) fn request_active(
    tasks: &Mutex<PluginTasks>,
    requests: &UnboundedSender<Request>,
    request: Request,
) -> bool {
    let tasks = lock(tasks);
    !tasks.stopped && requests.send(request).is_ok()
}

/// Held while a plugin's question waits for its answer.
struct Asking(Arc<Mutex<PluginTasks>>);

impl Drop for Asking {
    fn drop(&mut self) {
        lock(&self.0).asking = false;
    }
}

/// A plugin's question: its title and its verb. The plugin's name is not
/// a message: it says nothing about what is asked.
fn plugin_question(title: String, verb: String) -> Dialog {
    Dialog::confirm(title, None, verb, Role::Destructive, Vec::new())
}

/// A plugin's question with several verbs: `cancel` first, as Escape's,
/// then the verbs, the first of them Return's.
fn plugin_choice(title: String, verbs: &[String], cancel: &str) -> Dialog {
    let actions = std::iter::once(Action::cancel(cancel))
        .chain(verbs.iter().map(|verb| Action::confirm(verb)));
    Dialog::new(title, None, Vec::new(), actions.collect())
}

/// A plugin's question for a name: one text field starting at `initial`,
/// then Cancel and the verb.
fn plugin_text(title: String, verb: &str, initial: String) -> Dialog {
    let field = Field { initial, ..Field::new("", FieldKind::Text) };
    let actions = vec![Action::cancel("Cancel"), Action::confirm(verb)];
    Dialog::new(title, None, vec![field], actions)
}

/// What a text question's reply typed, when it chose the verb (action 1).
fn typed(reply: Option<Reply>) -> Option<String> {
    reply.filter(|reply| reply.action == 1).and_then(|reply| reply.values.into_iter().next())
}

/// A plugin's question on the window; the person's reply reaches
/// `answered`. `false` when the window is gone.
fn present(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    dialog: Dialog,
    answered: impl FnOnce(Option<Reply>) + Send + 'static,
) -> bool {
    let Ok(pending) = this.update_in(cx, |_, window, _| {
        platform::present_for_question();
        platform::ask(window, &dialog)
    }) else {
        answered(None);
        return false;
    };
    // Off the loop: an open question holds up no other plugin's request.
    cx.background_executor().spawn(async move { answered(pending.await.ok().flatten()) }).detach();
    true
}

/// A plugin's question on the window. `false` when the window is gone.
pub(super) fn answer_confirm(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    title: String,
    verb: String,
    reply: oneshot::Sender<bool>,
) -> bool {
    present(this, cx, plugin_question(title, verb), move |answer| {
        _ = reply.send(answer.map(|answer| answer.action) == Some(1))
    })
}

/// A plugin's question with several verbs. `false` when the window is gone.
pub(super) fn answer_choose(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    question: (String, Vec<String>, String),
    reply: oneshot::Sender<Option<usize>>,
) -> bool {
    let (title, verbs, cancel) = question;
    present(this, cx, plugin_choice(title, &verbs, &cancel), move |answer| {
        _ = reply.send(answer.and_then(|answer| answer.action.checked_sub(1)))
    })
}

/// A plugin's question for a name. `false` when the window is gone.
pub(super) fn answer_text(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    question: (String, String, String),
    reply: oneshot::Sender<Option<String>>,
) -> bool {
    let (title, verb, initial) = question;
    present(this, cx, plugin_text(title, &verb, initial), move |answer| {
        _ = reply.send(typed(answer))
    })
}

impl DesktopHost {
    fn store(&self) -> std::sync::MutexGuard<'_, Store> {
        lock(&self.store)
    }

    fn request(&self, request: Request) -> bool {
        request_active(&self.tasks, &self.requests, request)
    }

    fn request_menu(
        &self,
        items: Vec<MenuItem>,
        position: Option<(f32, f32)>,
    ) -> BoxFuture<Option<usize>> {
        let (reply, answer) = oneshot::channel();
        self.request(Request::Menu { items, position, reply });
        Box::pin(async move { answer.await.ok().flatten() })
    }

    /// Sends a question, one at a time. `None` when another is up, or the
    /// plugin is retired; the guard ends the question when it is dropped.
    fn ask_one(&self, request: Request) -> Option<Asking> {
        let mut tasks = lock(&self.tasks);
        if tasks.stopped || tasks.asking || self.requests.send(request).is_err() {
            return None;
        }
        tasks.asking = true;
        Some(Asking(self.tasks.clone()))
    }
}

impl Host for DesktopHost {
    fn network_allowed(&self, url: &str) -> bool {
        !lock(&self.tasks).stopped && self.store().network_allowed(&self.plugin, url)
    }
    fn spawn(&self, task: BoxFuture<()>) {
        drop(lock(&self.tasks).spawn(&self.runtime, task));
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<()> {
        Box::pin(tokio::time::sleep(duration))
    }

    fn refresh(&self) {
        self.request(Request::Refresh);
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        let scheme = url.split_once("://").map(|(scheme, _)| scheme.to_ascii_lowercase());
        if !matches!(scheme.as_deref(), Some("http" | "https")) {
            return Err(format!("{} may open only web addresses", self.plugin));
        }
        self.request(Request::Open(url.to_owned()))
            .then_some(())
            .ok_or_else(|| "the plugin is inactive or the window is gone".into())
    }

    fn open_settings(&self, url: &str) -> bool {
        self.request(Request::OpenSettings(url.to_owned()))
    }

    fn focus(&self, request: FocusRequest) -> BoxFuture<Focused> {
        let (reply, answer) = oneshot::channel();
        self.request(Request::FindTerminal { request, reply });
        Box::pin(async move { answer.await.unwrap_or(Focused::None) })
    }

    fn get(&self, key: &str) -> Option<String> {
        self.store().get(&self.plugin, key)
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        let tasks = lock(&self.tasks);
        if tasks.stopped {
            return Err(format!("{} is no longer running.", self.plugin));
        }
        match self.store().set(&self.plugin, key, value) {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!("{} keeps all it may.", self.plugin)),
            Err(error) => {
                eprintln!("cordis-desktop: plugins: {}: {error}", self.plugin);
                Err(error.to_string())
            }
        }
    }

    fn confirm(&self, title: &str, verb: &str) -> BoxFuture<bool> {
        let (reply, answer) = oneshot::channel();
        let request = Request::Confirm { title: title.to_owned(), verb: verb.to_owned(), reply };
        let Some(asking) = self.ask_one(request) else { return Box::pin(async { false }) };
        Box::pin(async move {
            let _asking = asking;
            answer.await.unwrap_or(false)
        })
    }

    fn choose(&self, title: &str, verbs: &[&str], cancel: &str) -> BoxFuture<Option<usize>> {
        let (reply, answer) = oneshot::channel();
        let verbs = verbs.iter().map(|verb| (*verb).to_owned()).collect();
        let request =
            Request::Choose { question: (title.to_owned(), verbs, cancel.to_owned()), reply };
        let Some(asking) = self.ask_one(request) else { return Box::pin(async { None }) };
        Box::pin(async move {
            let _asking = asking;
            answer.await.ok().flatten()
        })
    }

    fn ask_text(&self, title: &str, verb: &str, initial: &str) -> BoxFuture<Option<String>> {
        let (reply, answer) = oneshot::channel();
        let request = Request::AskText {
            question: (title.to_owned(), verb.to_owned(), initial.to_owned()),
            reply,
        };
        let Some(asking) = self.ask_one(request) else { return Box::pin(async { None }) };
        Box::pin(async move {
            let _asking = asking;
            answer.await.ok().flatten()
        })
    }

    fn menu(&self, items: Vec<MenuItem>) -> BoxFuture<Option<usize>> {
        self.request_menu(items, None)
    }

    #[cfg(windows)]
    fn menu_at(&self, x: f32, y: f32, items: Vec<MenuItem>) -> BoxFuture<Option<usize>> {
        self.request_menu(items, Some((x, y)))
    }

    fn choose_folder(&self, key: &str) {
        self.request(Request::ChooseFolder { plugin: self.plugin.clone(), key: key.to_owned() });
    }

    fn home_folder(&self) -> Option<String> {
        cordis_desktop_core::home::folder().map(|folder| folder.display().to_string())
    }

    fn can_quick_look(&self) -> bool {
        cfg!(any(target_os = "macos", windows))
    }

    fn quick_look(&self, paths: Vec<String>) -> BoxFuture<bool> {
        let (reply, answer) = oneshot::channel();
        self.request(Request::QuickLook { expected: None, paths, reply });
        Box::pin(async move { answer.await.unwrap_or(false) })
    }

    fn replace_quick_look(&self, expected: Vec<String>, paths: Vec<String>) -> BoxFuture<bool> {
        let (reply, answer) = oneshot::channel();
        self.request(Request::QuickLook { expected: Some(expected), paths, reply });
        Box::pin(async move { answer.await.unwrap_or(false) })
    }

    fn notice(&self, notice: Notice) {
        self.request(Request::Notice { plugin: self.plugin.clone(), notice });
    }

    fn deliver_notification(&self, notice: Notification) -> BoxFuture<bool> {
        let (reply, answer) = oneshot::channel();
        self.request(Request::Notify { plugin: self.plugin.clone(), notice, reply });
        Box::pin(async move {
            tokio::time::timeout(Duration::from_secs(5), answer)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or(false)
        })
    }

    fn notify_devices(
        &self,
        notice: Notification,
        target: Option<TerminalTarget>,
    ) -> BoxFuture<bool> {
        let (reply, answer) = oneshot::channel();
        let plugin = self.plugin.clone();
        self.request(Request::NotifyDevices { plugin, notice, target, reply });
        Box::pin(async move {
            tokio::time::timeout(Duration::from_secs(5), answer)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or(false)
        })
    }

    fn notification_permission(&self, request: bool) -> BoxFuture<bool> {
        let (reply, answer) = oneshot::channel();
        self.request(Request::NotificationPermission { request, reply });
        let task = lock(&self.tasks).spawn(
            &self.runtime,
            Box::pin(async move {
                tokio::time::timeout(Duration::from_secs(if request { 120 } else { 5 }), answer)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or(false)
            }),
        );
        Box::pin(async move {
            match task {
                Some(task) => task.await.unwrap_or(false),
                None => false,
            }
        })
    }

    fn companion_settings(&self, url: &str) -> BoxFuture<Option<String>> {
        let (reply, answer) = oneshot::channel();
        self.request(Request::CompanionSettings {
            plugin: self.plugin.clone(),
            url: url.to_owned(),
            reply,
        });
        Box::pin(async move { answer.await.ok().flatten() })
    }

    fn ensure_companion(&self, url: &str) -> BoxFuture<bool> {
        let (reply, answer) = oneshot::channel();
        self.request(Request::CompanionService {
            plugin: self.plugin.clone(),
            url: url.to_owned(),
            reply,
        });
        Box::pin(async move {
            let Some(executable) = answer.await.ok().flatten() else { return false };
            tokio::task::spawn_blocking(move || {
                let mut command = std::process::Command::new(executable);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
                }
                command
                    .arg("ensure")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success())
            })
            .await
            .unwrap_or(false)
        })
    }

    fn dismiss_panel(&self) {
        self.request(Request::Dismiss { plugin: self.plugin.clone() });
    }

    fn copy_text(&self, text: String) {
        self.request(Request::CopyText(text));
    }

    fn reveal_file(&self, path: String) -> BoxFuture<bool> {
        let (reply, answer) = oneshot::channel();
        self.request(Request::RevealFile { path, reply });
        Box::pin(async move { answer.await.unwrap_or(false) })
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use crate::plugin_host::surface::{InputSeq, SessionSurface};
    use cordis_desktop_core::split::PaneId;
    use cordis_plugin::Surface;
    use tokio::sync::watch;

    #[test]
    fn stopping_an_activation_cancels_work_and_rejects_more_work() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mut tasks = PluginTasks::default();
        let (started, ready) = oneshot::channel();
        let task = tasks
            .spawn(
                runtime.handle(),
                Box::pin(async move {
                    let _ = started.send(());
                    std::future::pending::<()>().await;
                }),
            )
            .unwrap();
        runtime.block_on(ready).unwrap();
        tasks.stop();
        assert!(runtime.block_on(task).unwrap_err().is_cancelled());
        assert!(tasks.spawn(runtime.handle(), Box::pin(async {})).is_none());
        tasks.stop();

        // Reactivation has a new scope; it must not revive the retired host.
        let mut fresh = PluginTasks::default();
        let task = fresh.spawn(runtime.handle(), Box::pin(async { 42 })).unwrap();
        assert_eq!(runtime.block_on(task).unwrap(), 42);
        assert!(tasks.spawn(runtime.handle(), Box::pin(async {})).is_none());
    }

    #[test]
    fn dropping_an_activation_cancels_its_tasks() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mut tasks = PluginTasks::default();
        let task = tasks.spawn(runtime.handle(), Box::pin(std::future::pending::<()>())).unwrap();
        drop(tasks);
        assert!(runtime.block_on(task).unwrap_err().is_cancelled());
    }

    #[test]
    fn a_retired_host_cannot_request_ui_or_overwrite_reactivated_preferences() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (requests, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let old = DesktopHost {
            plugin: "test.plugin".into(),
            runtime: runtime.handle().clone(),
            store: Arc::new(Mutex::new(Store::in_memory())),
            requests,
            tasks: Arc::default(),
        };
        let surface = |host: &DesktopHost| SessionSurface {
            pane: PaneId(1),
            plugin: host.plugin.clone(),
            session: watch::channel(None).1,
            requests: host.requests.clone(),
            input: InputSeq::new(),
            ttys: Arc::default(),
            tasks: host.tasks.clone(),
        };
        let old_surface = surface(&old);
        old_surface.show();
        assert!(matches!(receiver.try_recv(), Ok(Request::Show { .. })));
        let url = "https://example.com/events";
        old.store().grant_network(&old.plugin, &[url.into()]).unwrap();
        old.set("group", "status").unwrap();
        assert!(old.network_allowed(url));
        assert!(old.open_settings("test://settings"));
        assert!(matches!(receiver.try_recv(), Ok(Request::OpenSettings(_))));
        old.tasks.lock().unwrap().stop();
        let fresh = DesktopHost {
            plugin: old.plugin.clone(),
            runtime: old.runtime.clone(),
            store: old.store.clone(),
            requests: old.requests.clone(),
            tasks: Arc::default(),
        };
        assert_eq!(fresh.get("group").as_deref(), Some("status"));
        fresh.set("group", "machine").unwrap();
        assert!(old.set("group", "priority").is_err(), "a retired host is told, not ignored");
        assert_eq!(fresh.get("group").as_deref(), Some("machine"));
        assert!(!old.network_allowed(url));
        assert!(fresh.network_allowed(url));
        old.refresh();
        assert!(!old.open_settings("test://settings"));
        assert!(!runtime.block_on(old.notification_permission(true)));
        assert!(!runtime.block_on(old.deliver_notification(Notification {
            title: "Late".into(),
            body: String::new(),
            sound: false,
            activation: None,
        })));
        // The surface it was handed is retired with it.
        assert!(!runtime.block_on(old_surface.reconnect()));
        old_surface.show();
        old_surface.focus();
        old_surface.dismiss();
        old_surface.run_line("echo late");
        assert!(old_surface.input.lock().queue.is_empty());
        assert!(receiver.try_recv().is_err());
        fresh.refresh();
        assert!(matches!(receiver.try_recv(), Ok(Request::Refresh)));
        let fresh_surface = surface(&fresh);
        drop(fresh_surface.reconnect());
        assert!(matches!(receiver.try_recv(), Ok(Request::Reconnect { .. })));
    }

    #[test]
    fn a_plugin_asks_one_question_at_a_time_and_its_name_is_no_message() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (requests, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let host = DesktopHost {
            plugin: "test.plugin".into(),
            runtime: runtime.handle().clone(),
            store: Arc::new(Mutex::new(Store::in_memory())),
            requests,
            tasks: Arc::default(),
        };
        let first = host.confirm("End?", "End");
        let Ok(Request::Confirm { title, verb, reply }) = receiver.try_recv() else {
            panic!("a question")
        };
        // A second one while the first is up is declined without a dialog.
        assert!(!runtime.block_on(host.confirm("Again?", "End")));
        assert!(receiver.try_recv().is_err());
        let dialog = plugin_question(title, verb);
        assert_eq!(dialog.title, "End?");
        assert_eq!(dialog.message, None, "the plugin's name says nothing about what is asked");
        reply.send(true).unwrap();
        assert!(runtime.block_on(first));
        // Answered or abandoned, the next one is shown.
        drop(host.confirm("Abandoned?", "End"));
        assert!(matches!(receiver.try_recv(), Ok(Request::Confirm { .. })));
        drop(host.confirm("Next?", "End"));
        assert!(matches!(receiver.try_recv(), Ok(Request::Confirm { .. })));
    }

    #[test]
    fn a_plugin_asks_for_a_name_with_one_field_and_hears_only_the_verb() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (requests, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let host = DesktopHost {
            plugin: "test.plugin".into(),
            runtime: runtime.handle().clone(),
            store: Arc::new(Mutex::new(Store::in_memory())),
            requests,
            tasks: Arc::default(),
        };
        let asked = host.ask_text("Rename Session", "Rename", "dev");
        let Ok(Request::AskText { question, reply }) = receiver.try_recv() else {
            panic!("a text question")
        };
        // One question at a time, as with every other.
        assert_eq!(runtime.block_on(host.ask_text("Again", "Rename", "")), None);
        let (title, verb, initial) = question;
        let dialog = plugin_text(title, &verb, initial);
        assert_eq!(dialog.title, "Rename Session");
        assert_eq!(dialog.message, None);
        assert_eq!(dialog.fields.len(), 1);
        assert_eq!(dialog.fields[0].initial, "dev");
        assert_eq!(dialog.fields[0].kind, FieldKind::Text);
        let titles: Vec<_> = dialog.actions.iter().map(|action| action.title.as_str()).collect();
        assert_eq!(titles, ["Cancel", "Rename"]);
        reply.send(typed(Some(Reply::new(1, vec!["ops".into()])))).unwrap();
        assert_eq!(runtime.block_on(asked).as_deref(), Some("ops"));
        assert_eq!(typed(Some(Reply::new(0, vec!["ops".into()]))), None);
        assert_eq!(typed(None), None);
    }

    #[test]
    fn a_plugin_keeps_a_bounded_amount_and_the_page_hears_refused() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (requests, _receiver) = tokio::sync::mpsc::unbounded_channel();
        let host = DesktopHost {
            plugin: "test.plugin".into(),
            runtime: runtime.handle().clone(),
            store: Arc::new(Mutex::new(Store::in_memory())),
            requests,
            tasks: Arc::default(),
        };
        let mut kept = 0;
        while kept < 1000 && host.set(&format!("key-{kept}"), "v").is_ok() {
            kept += 1;
        }
        assert_eq!(kept, 256);
        assert_eq!(host.get("key-256"), None);
    }
}
