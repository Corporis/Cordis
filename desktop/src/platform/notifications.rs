//! Notification Center delivery and activation, on a Mac and an iPhone.

use std::cell::OnceCell;
use std::ptr::NonNull;
use std::sync::Mutex;

use block2::{DynBlock, RcBlock};
use cordis_desktop_core::sync::lock;
#[cfg(target_os = "macos")]
use cordis_plugin::Notification;
use objc2::{AnyThread, define_class, msg_send, rc::Retained, runtime::ProtocolObject};
use objc2_foundation::{NSBundle, NSError, NSObject, NSObjectProtocol, NSString};
#[cfg(target_os = "macos")]
use objc2_user_notifications::UNNotificationSound;
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSettings,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use tokio::sync::oneshot;

thread_local! {
    static DELEGATE: OnceCell<Retained<Delegate>> = const { OnceCell::new() };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "CordisDesktopNotificationDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn present(
            &self,
            _center: &UNUserNotificationCenter,
            notification: &UNNotification,
            finish: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            let mut options =
                UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List;
            if notification.request().content().sound().is_some() {
                options |= UNNotificationPresentationOptions::Sound;
            }
            finish.call((options,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn activate(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            finish: &DynBlock<dyn Fn()>,
        ) {
            // SAFETY: this framework constant lives for the process lifetime.
            if *response.actionIdentifier() == *unsafe { UNNotificationDefaultActionIdentifier } {
                let identifier = response.notification().request().identifier().to_string();
                // A plugin's page is a Mac's (`plugin_host::pages`).
                #[cfg(target_os = "macos")]
                if let Ok((_, plugin, Some(token))) =
                    serde_json::from_str::<(String, String, Option<String>)>(&identifier)
                {
                    super::push_command(super::Command::PluginNotification { plugin, token });
                }
                if let Ok((_, from)) = serde_json::from_str::<(String, FromTerminal)>(&identifier) {
                    super::push_command(super::Command::TerminalNotification(from.terminal));
                }
                // Another device's notice, pushed by iCloud: its payload,
                // for the Apple services to read.
                #[cfg(target_os = "ios")]
                if let Some(payload) = payload(response) {
                    super::push_command(super::Command::OpenedNotice(payload));
                }
            }
            finish.call(());
        }
    }
);

/// A pushed notification's `userInfo`, as JSON; `None` for one this app
/// posted itself, which carries none.
#[cfg(target_os = "ios")]
fn payload(response: &UNNotificationResponse) -> Option<serde_json::Value> {
    use objc2_foundation::{NSJSONSerialization, NSJSONWritingOptions};
    let info = response.notification().request().content().userInfo();
    if info.count() == 0 {
        return None;
    }
    // SAFETY: a notification's userInfo is a property list, which is an
    // object NSJSONSerialization accepts or refuses with an error.
    let data = unsafe {
        if !NSJSONSerialization::isValidJSONObject(&info) {
            return None;
        }
        NSJSONSerialization::dataWithJSONObject_options_error(&info, NSJSONWritingOptions::empty())
    }
    .ok()?;
    serde_json::from_slice(&data.to_vec()).ok()
}

pub(crate) fn install() -> Option<Retained<UNUserNotificationCenter>> {
    NSBundle::mainBundle().bundleIdentifier()?;
    let center = UNUserNotificationCenter::currentNotificationCenter();
    DELEGATE.with(|slot| {
        let delegate = slot.get_or_init(|| {
            // SAFETY: a fresh NSObject subclass with no ivars.
            unsafe { msg_send![Delegate::alloc(), init] }
        });
        center.setDelegate(Some(ProtocolObject::from_ref(&**delegate)));
    });
    Some(center)
}

fn complete(reply: &Mutex<Option<oneshot::Sender<bool>>>, delivered: bool) {
    if let Some(reply) = lock(reply).take() {
        let _ = reply.send(delivered);
    }
}

pub(crate) fn permission(request: bool, reply: oneshot::Sender<bool>) {
    let Some(center) = install() else { return };
    let reply = std::sync::Arc::new(Mutex::new(Some(reply)));
    let settings = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: the notification center supplies a live settings object to its callback.
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        if status == UNAuthorizationStatus::NotDetermined && request {
            let reply = reply.clone();
            let done = RcBlock::new(move |granted: objc2::runtime::Bool, _error: *mut NSError| {
                complete(&reply, granted.as_bool());
            });
            UNUserNotificationCenter::currentNotificationCenter()
                .requestAuthorizationWithOptions_completionHandler(
                    UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
                    &done,
                );
        } else {
            complete(
                &reply,
                matches!(
                    status,
                    UNAuthorizationStatus::Authorized | UNAuthorizationStatus::Provisional
                ),
            );
        }
    });
    center.getNotificationSettingsWithCompletionHandler(&settings);
}

/// A terminal's notification: which one clicking it shows.
#[derive(serde::Serialize, serde::Deserialize)]
struct FromTerminal {
    terminal: u64,
}

/// A terminal's program asked for attention while nobody watched it:
/// `title` names the terminal. Clicking it brings that terminal forward.
/// Delivered only once notifications are allowed (`permission`).
pub(crate) fn deliver_terminal(terminal: u64, title: &str, body: &str) {
    let Some(center) = install() else { return };
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    content.setThreadIdentifier(&NSString::from_str(&format!("terminal-{terminal}")));
    let identifier =
        serde_json::json!([uuid::Uuid::new_v4(), FromTerminal { terminal }]).to_string();
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&identifier),
        &content,
        None,
    );
    center.addNotificationRequest_withCompletionHandler(&request, None);
}

#[cfg(target_os = "macos")]
pub(crate) fn deliver(plugin: &str, notice: Notification, reply: oneshot::Sender<bool>) {
    let Some(center) = install() else { return };
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&notice.title));
    content.setBody(&NSString::from_str(if notice.body.is_empty() {
        &notice.title
    } else {
        &notice.body
    }));
    if notice.sound {
        content.setSound(Some(&UNNotificationSound::defaultSound()));
    }
    if let Some(token) = &notice.activation {
        content.setThreadIdentifier(&NSString::from_str(token));
    }
    let identifier =
        serde_json::json!([uuid::Uuid::new_v4(), plugin, notice.activation]).to_string();
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&identifier),
        &content,
        None,
    );
    let reply = Mutex::new(Some(reply));
    let done = RcBlock::new(move |error: *mut NSError| complete(&reply, error.is_null()));
    center.addNotificationRequest_withCompletionHandler(&request, Some(&done));
}
