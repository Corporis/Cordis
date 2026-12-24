//! What a plugin's work sends to the window, and the loop that answers it.

use std::path::PathBuf;

use cordis_core::terminal::Input;
use cordis_desktop_core::split::PaneId;
use cordis_plugin::{
    BoxFuture, FocusRequest, Focused, MenuItem, Notice, Notification, TerminalTarget,
};
use gpui::{AsyncWindowContext, WeakEntity};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

#[cfg(any(target_os = "macos", windows))]
use super::edit::{self, EditAction};
use super::surface::{self, Job, typed_line};
use super::{host, inspector, lifecycle, routing};
use crate::platform;
use crate::workspace::Desktop;

/// What a plugin's work asks of the window, or of the key queue.
pub(super) enum Request {
    Refresh,
    Open(String),
    OpenSettings(String),
    FindTerminal {
        request: FocusRequest,
        reply: oneshot::Sender<Focused>,
    },
    Reconnect {
        pane: PaneId,
        plugin: String,
        reply: oneshot::Sender<bool>,
    },
    #[cfg(any(target_os = "macos", windows))]
    Edit {
        action: EditAction,
        reply: oneshot::Sender<Option<serde_json::Value>>,
    },
    Focus(PaneId),
    /// A word by the pointer over `pane`, on a link it opened.
    LinkNote {
        pane: PaneId,
        note: String,
    },
    Dismiss {
        plugin: String,
    },
    Confirm {
        title: String,
        verb: String,
        reply: oneshot::Sender<bool>,
    },
    Choose {
        /// The title, the verbs, and the way out.
        question: (String, Vec<String>, String),
        reply: oneshot::Sender<Option<usize>>,
    },
    /// The title, the verb, and what the field starts as.
    AskText {
        question: (String, String, String),
        reply: oneshot::Sender<Option<String>>,
    },
    Menu {
        items: Vec<MenuItem>,
        position: Option<(f32, f32)>,
        reply: oneshot::Sender<Option<usize>>,
    },
    /// Another terminal on `pane`'s host.
    NewShell(PaneId),
    /// Looks up `pane`'s remote shell tty for the surfaces that asked.
    FindShellTty(PaneId),
    /// Where `pane`'s terminal is working as an attachment knows it — the
    /// pane tmux shows — when one does.
    AttachedDirectory {
        pane: PaneId,
        reply: oneshot::Sender<Option<BoxFuture<Option<String>>>>,
    },
    /// `pane`'s own name; empty gives it back.
    Rename {
        pane: PaneId,
        name: String,
    },
    /// A folder for the plugin to keep under `key`.
    ChooseFolder {
        plugin: String,
        key: String,
    },
    QuickLook {
        expected: Option<Vec<String>>,
        paths: Vec<String>,
        reply: oneshot::Sender<bool>,
    },
    /// A note in the window (`Host::notice`).
    Notice {
        plugin: String,
        notice: Notice,
    },
    /// The system's notification (`Host::deliver_notification`).
    Notify {
        plugin: String,
        notice: Notification,
        reply: oneshot::Sender<bool>,
    },
    /// A notification on the person's other devices (`Host::notify_devices`).
    NotifyDevices {
        plugin: String,
        notice: Notification,
        target: Option<TerminalTarget>,
        reply: oneshot::Sender<bool>,
    },
    NotificationPermission {
        request: bool,
        reply: oneshot::Sender<bool>,
    },
    CompanionSettings {
        plugin: String,
        url: String,
        reply: oneshot::Sender<Option<String>>,
    },
    CompanionService {
        plugin: String,
        url: String,
        reply: oneshot::Sender<Option<PathBuf>>,
    },
    CopyText(String),
    RevealFile {
        path: String,
        reply: oneshot::Sender<bool>,
    },
    Waits {
        pane: PaneId,
        reply: oneshot::Sender<bool>,
    },
    Prepare {
        pane: PaneId,
        reply: oneshot::Sender<BoxFuture<()>>,
    },
    Deliver {
        pane: PaneId,
        inputs: Vec<Input>,
        guarded: bool,
        done: oneshot::Sender<()>,
    },
    Show {
        plugin: String,
    },
}

/// Runs one queued job. `false` when the window is gone.
pub(super) async fn drive(requests: &UnboundedSender<Request>, job: Job) -> bool {
    let (pane, inputs, guarded) = match job {
        Job::Send { pane, input } => (pane, vec![input], false),
        Job::Line { pane, line } => (pane, typed_line(&line), true),
    };
    let Some(waiting) = roundtrip(requests, |reply| Request::Waits { pane, reply }).await else {
        return false;
    };
    if waiting {
        let Some(restore) = roundtrip(requests, |reply| Request::Prepare { pane, reply }).await
        else {
            return false;
        };
        restore.await;
    }
    let (done, answer) = oneshot::channel();
    if requests.send(Request::Deliver { pane, inputs, guarded, done }).is_err() {
        return false;
    }
    answer.await.is_ok()
}

pub(super) async fn roundtrip<T: Send>(
    requests: &UnboundedSender<Request>,
    request: impl FnOnce(oneshot::Sender<T>) -> Request,
) -> Option<T> {
    let (reply, answer) = oneshot::channel();
    requests.send(request(reply)).ok()?;
    answer.await.ok()
}

/// One request. `false` when the window is gone and the loop should stop.
pub(super) async fn answer(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    request: Request,
) -> bool {
    match request {
        Request::Refresh => refresh(this, cx),
        Request::Open(url) => open(this, cx, url),
        Request::OpenSettings(url) => open_settings(this, cx, url),
        Request::FindTerminal { request, reply } => {
            routing::answer_find_terminal(this, cx, request, reply)
        }
        Request::Focus(pane) => routing::answer_focus(this, cx, pane),
        Request::LinkNote { pane, note } => routing::answer_link_note(this, cx, pane, note),
        Request::Reconnect { pane, plugin, reply } => {
            lifecycle::answer_reconnect(this, cx, pane, plugin, reply)
        }
        #[cfg(any(target_os = "macos", windows))]
        Request::Edit { action, reply } => edit::answer_edit(this, cx, action, reply),
        Request::Dismiss { plugin } => inspector::answer_dismiss(this, cx, plugin),
        Request::Show { plugin } => inspector::answer_show(this, cx, plugin),
        Request::Confirm { title, verb, reply } => {
            host::answer_confirm(this, cx, title, verb, reply)
        }
        Request::Choose { question, reply } => host::answer_choose(this, cx, question, reply),
        Request::AskText { question, reply } => host::answer_text(this, cx, question, reply),
        Request::Menu { items, position, reply } => menu(cx, items, position, reply),
        Request::NewShell(pane) => routing::answer_new_shell(this, cx, pane),
        Request::FindShellTty(pane) => super::shell_tty::answer_find(this, cx, pane),
        Request::AttachedDirectory { pane, reply } => this
            .update(cx, |this, _| {
                let _ = reply.send(this.plugins.attachments.working_directory(pane));
            })
            .is_ok(),
        Request::Rename { pane, name } => routing::answer_rename(this, cx, pane, &name),
        Request::ChooseFolder { plugin, key } => choose_folder(this, cx, plugin, key),
        Request::QuickLook { expected, paths, reply } => {
            let shown = match expected {
                Some(expected) => platform::replace_quick_look(&expected, &paths),
                None => platform::quick_look(&paths),
            };
            let _ = reply.send(shown);
            true
        }
        Request::Notice { plugin, notice } => {
            this.update(cx, |this, cx| this.post_note(&plugin, notice, cx)).is_ok()
        }
        Request::Notify { plugin, notice, reply } => notify(plugin, notice, reply),
        Request::NotifyDevices { plugin, notice, target, reply } => {
            notify_devices(this, cx, plugin, notice, target, reply)
        }
        Request::NotificationPermission { request, reply } => {
            notification_permission(request, reply)
        }
        Request::CompanionSettings { plugin, url, reply } => companion_settings(plugin, url, reply),
        Request::CompanionService { plugin, url, reply } => companion_service(plugin, url, reply),
        Request::CopyText(text) => copy_text(this, cx, text),
        Request::RevealFile { path, reply } => reveal_file(path, reply),
        Request::Waits { pane, reply } => surface::answer_waits(this, cx, pane, reply),
        Request::Prepare { pane, reply } => surface::answer_prepare(this, cx, pane, reply),
        Request::Deliver { pane, inputs, guarded, done } => {
            surface::answer_deliver(this, cx, pane, inputs, guarded, done)
        }
    }
}

fn refresh(this: &WeakEntity<Desktop>, cx: &mut AsyncWindowContext) -> bool {
    this.update_in(cx, |this, _window, cx| {
        #[cfg(windows)]
        if this.plugins.pages.take_popup_escape()
            && this.dismiss_plugin_popup_and_focus(_window, cx)
        {
            return;
        }
        #[cfg(any(target_os = "macos", target_os = "ios", windows))]
        this.plugins.pages.flush();
        this.sync_plugins(cx);
        // A page can change its height or finish loading without changing
        // the status label. Native child views still need a placement pass.
        cx.notify();
    })
    .is_ok()
}

fn open(this: &WeakEntity<Desktop>, cx: &mut AsyncWindowContext, url: String) -> bool {
    this.update_in(cx, |this, _, cx| {
        cx.open_url(&url);
        this.sync_plugins(cx);
    })
    .is_ok()
}

fn open_settings(this: &WeakEntity<Desktop>, cx: &mut AsyncWindowContext, url: String) -> bool {
    this.update_in(cx, |_, _, _| {
        platform::open_plugin_settings(&url);
    })
    .is_ok()
}

#[cfg(target_os = "macos")]
fn notify(plugin: String, notice: Notification, reply: oneshot::Sender<bool>) -> bool {
    platform::notifications::deliver(&plugin, notice, reply);
    true
}

/// No system notifications here yet: the plugin hears that it was not
/// delivered, and may post a notice instead.
#[cfg(not(any(target_os = "macos", windows)))]
fn notify(_: String, _: Notification, reply: oneshot::Sender<bool>) -> bool {
    let _ = reply.send(false);
    true
}

#[cfg(windows)]
fn notify(plugin: String, notice: Notification, reply: oneshot::Sender<bool>) -> bool {
    let _ = reply.send(platform::notifications::deliver(plugin, notice));
    true
}

/// Handed to the Apple services, which save it to this Apple ID's iCloud for
/// its iPhones to show. Only a Mac carries them.
/// A tap there opens `target`: the record carries it as
/// `notice_target_json` writes it, and beside it goes this Mac's Handoff
/// offer while it has one, encrypted: how the phone reaches a terminal that
/// is open here (Decisions/0042).
fn notify_devices(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    plugin: String,
    notice: Notification,
    target: Option<TerminalTarget>,
    reply: oneshot::Sender<bool>,
) -> bool {
    #[cfg(target_os = "macos")]
    let sent = {
        let offer = target
            .as_ref()
            .and_then(|_| this.update(cx, |this, _| this.mac_offer()).ok().flatten());
        let mac = offer.as_ref().map(|offer| offer.machine.as_str());
        let request = serde_json::json!({
            "action": "deviceNotice",
            "plugin": plugin,
            "title": notice.title,
            "body": notice.body,
            "target": target
                .as_ref()
                .map(|target| cordis_desktop_core::web_plugins::notice_target_json(target, mac)),
            "mac": mac,
            "offer": offer.as_ref().map(|offer| offer.user_info().to_string()),
        });
        matches!(platform::apple_service(&request), Some(Ok(serde_json::Value::Bool(true))))
    };
    #[cfg(not(target_os = "macos"))]
    let sent = {
        let _ = (this, cx, plugin, notice, target);
        false
    };
    let _ = reply.send(sent);
    true
}

fn notification_permission(request: bool, reply: oneshot::Sender<bool>) -> bool {
    #[cfg(target_os = "macos")]
    platform::notifications::permission(request, reply);
    #[cfg(windows)]
    {
        let _ = request;
        let _ = reply.send(platform::notifications::permission());
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = request;
        let _ = reply.send(false);
    }
    true
}

fn companion_settings(plugin: String, url: String, reply: oneshot::Sender<Option<String>>) -> bool {
    #[cfg(any(target_os = "macos", windows))]
    let value = platform::companion_settings(&plugin, &url);
    #[cfg(not(any(target_os = "macos", windows)))]
    let value = {
        let _ = (plugin, url);
        None
    };
    let _ = reply.send(value);
    true
}

fn companion_service(plugin: String, url: String, reply: oneshot::Sender<Option<PathBuf>>) -> bool {
    #[cfg(any(target_os = "macos", windows))]
    let value = platform::companion_service(&plugin, &url);
    #[cfg(not(any(target_os = "macos", windows)))]
    let value = {
        let _ = (plugin, url);
        None
    };
    let _ = reply.send(value);
    true
}

/// A plugin's menu. The platform's tracking loop runs off
/// this loop, so other requests are answered meanwhile.
fn menu(
    cx: &mut AsyncWindowContext,
    items: Vec<MenuItem>,
    _position: Option<(f32, f32)>,
    reply: oneshot::Sender<Option<usize>>,
) -> bool {
    use cordis_desktop_core::tab_menu::Entry;
    let entries: Vec<Entry> = items
        .into_iter()
        .enumerate()
        .map(|(choice, item)| match item {
            MenuItem::Item { title, enabled } => {
                Entry::Item { title, enabled, checked: false, choice }
            }
            MenuItem::Separator => Entry::Separator,
        })
        .collect();
    cx.spawn(async move |_cx| {
        #[cfg(any(windows, target_os = "macos"))]
        {
            let menu = _cx.update(|window, cx| {
                let anchor = _position
                    .map(|(x, y)| gpui::point(gpui::px(x), gpui::px(y)))
                    .unwrap_or_else(|| window.mouse_position());
                crate::choice_menu::Anchor::at(anchor).show(&entries, window, cx)
            });
            let choice = match menu {
                Ok(menu) => menu.await.ok(),
                Err(_) => None,
            };
            let _ = reply.send(choice);
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = reply.send(platform::menu(&entries));
    })
    .detach();
    true
}

/// Asks for a folder, and keeps its path in the plugin's storage under
/// `key`, and the right to reach it at later launches. Settings shows it
/// at once when open.
fn choose_folder(
    this: &WeakEntity<Desktop>,
    cx: &mut AsyncWindowContext,
    plugin: String,
    key: String,
) -> bool {
    let this = this.clone();
    let start = cordis_desktop_core::home::folder().unwrap_or_default();
    cx.spawn(async move |cx| {
        let Some(path) = platform::choose_directory(&start) else { return };
        let reach = platform::keep_folder(&path);
        let _ = this.update(cx, |this, cx| {
            if let Err(error) = reach {
                eprintln!("cordis-desktop: plugins: {plugin}: {}: {error}", path.display());
                this.settings_notice("Folder Not Kept", &error, cx);
                return;
            }
            let kept = cordis_desktop_core::sync::lock(&this.plugins.store).set(
                &plugin,
                &key,
                &path.display().to_string(),
            );
            match kept {
                Ok(true) => {}
                Ok(false) => this.settings_notice(
                    "Folder Not Kept",
                    &format!("{plugin} keeps all it may."),
                    cx,
                ),
                Err(error) => {
                    eprintln!("cordis-desktop: plugins: {plugin}: {error}");
                    this.settings_notice("Folder Not Kept", &error.to_string(), cx);
                }
            }
            this.show_settings(cx);
        });
    })
    .detach();
    true
}

fn copy_text(this: &WeakEntity<Desktop>, cx: &mut AsyncWindowContext, text: String) -> bool {
    this.update_in(cx, |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text)))
        .is_ok()
}

fn reveal_file(path: String, reply: oneshot::Sender<bool>) -> bool {
    let _ = reply.send(platform::reveal_file(&path));
    true
}
