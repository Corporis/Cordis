//! Windows Notification Center delivery and activation while Cordis is running.

use std::cell::RefCell;
use std::collections::VecDeque;

use cordis_plugin::Notification;
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{
    NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotifier,
};
use windows::core::{IInspectable, h};

use crate::platform::{Command, push_command};

pub(crate) const APP_ID: &str = "dev.cordis.desktop";

thread_local! {
    static ACTIVE: RefCell<VecDeque<ToastNotification>> = const { RefCell::new(VecDeque::new()) };
}

fn notifier() -> windows::core::Result<ToastNotifier> {
    if let Ok(notifier) = ToastNotificationManager::CreateToastNotifier() {
        return Ok(notifier);
    }
    // The per-user identity allows a source build to send toasts without an installer.
    windows_registry::CURRENT_USER
        .create(format!("Software\\Classes\\AppUserModelId\\{APP_ID}"))?
        .set_string("DisplayName", "Cordis")?;
    ToastNotificationManager::CreateToastNotifierWithId(&APP_ID.into())
}

pub(crate) fn permission() -> bool {
    notifier().and_then(|notifier| notifier.Setting()).is_ok_and(enabled)
}

fn enabled(setting: NotificationSetting) -> bool {
    setting == NotificationSetting::Enabled
}

enum Activation {
    Plugin { plugin: String, token: String },
    Terminal(u64),
}

impl Activation {
    fn command(&self) -> Command {
        match self {
            Self::Plugin { plugin, token } => {
                Command::PluginNotification { plugin: plugin.clone(), token: token.clone() }
            }
            Self::Terminal(id) => Command::TerminalNotification(*id),
        }
    }

    fn handler(
        self,
        post: impl Fn(Command) + Send + 'static,
    ) -> TypedEventHandler<ToastNotification, IInspectable> {
        TypedEventHandler::new(move |_, _| {
            post(self.command());
            Ok(())
        })
    }
}

pub(crate) fn deliver(plugin: String, notice: Notification) -> bool {
    let activation = notice.activation.map(|token| Activation::Plugin { plugin, token });
    deliver_toast(&notice.title, &notice.body, notice.sound, activation)
}

pub(crate) fn deliver_terminal(terminal: u64, title: &str, body: &str) {
    deliver_toast(title, body, false, Some(Activation::Terminal(terminal)));
}

fn toast_document(title: &str, body: &str, sound: bool) -> windows::core::Result<XmlDocument> {
    let document = XmlDocument::new()?;
    document
        .LoadXml(h!("<toast><visual><binding template=\"ToastGeneric\" /></visual></toast>"))?;
    let binding = document.SelectSingleNode(h!("//binding"))?;
    for text in [title, body].into_iter().filter(|text| !text.is_empty()) {
        let element = document.CreateElement(h!("text"))?;
        element.SetInnerText(&text.into())?;
        binding.AppendChild(&element)?;
    }
    if !sound {
        let audio = document.CreateElement(h!("audio"))?;
        audio.SetAttribute(h!("silent"), h!("true"))?;
        document.DocumentElement()?.AppendChild(&audio)?;
    }
    Ok(document)
}

fn deliver_toast(title: &str, body: &str, sound: bool, activation: Option<Activation>) -> bool {
    let show = || -> windows::core::Result<bool> {
        let notifier = notifier()?;
        if !enabled(notifier.Setting()?) {
            return Ok(false);
        }
        let document = toast_document(title, body, sound)?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        if let Some(activation) = activation {
            toast.Activated(&activation.handler(push_command))?;
        }
        notifier.Show(&toast)?;
        ACTIVE.with_borrow_mut(|active| {
            active.push_back(toast);
            if active.len() > 64 {
                active.pop_front();
            }
        });
        Ok(true)
    };
    match show() {
        Ok(delivered) => delivered,
        Err(error) => {
            eprintln!("Could not send Windows notification: {error}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn a_terminal_toast_preserves_its_text_and_activates_the_right_pane() {
        let title = "Build <debug> & tests";
        let body = "完成";
        let document = toast_document(title, body, false).unwrap();
        let text = |query| {
            document.SelectSingleNode(query).unwrap().InnerText().unwrap().to_string_lossy()
        };
        assert_eq!(text(h!("//text[1]")), title);
        assert_eq!(text(h!("//text[2]")), body);
        assert!(document.GetXml().unwrap().to_string_lossy().contains("silent=\"true\""));

        let toast = ToastNotification::CreateToastNotification(&document).unwrap();
        let (send, received) = mpsc::channel();
        let handler = Activation::Terminal(42).handler(move |command| send.send(command).unwrap());
        toast.Activated(&handler).unwrap();
        handler.Invoke(&toast, None::<&IInspectable>).unwrap();
        assert!(matches!(received.try_recv(), Ok(Command::TerminalNotification(42))));
    }

    #[test]
    fn a_plugin_toast_keeps_its_activation_token() {
        let activation = Activation::Plugin { plugin: "files".into(), token: "upload".into() };
        assert!(matches!(
            activation.command(),
            Command::PluginNotification { plugin, token } if plugin == "files" && token == "upload"
        ));
    }
}
