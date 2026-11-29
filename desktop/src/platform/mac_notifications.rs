//! Notification Center delivery and activation for the GPUI app bundle.

use std::cell::OnceCell;
use std::ptr::NonNull;
use std::sync::Mutex;

use block2::{DynBlock, RcBlock};
use objc2::{AnyThread, define_class, msg_send, rc::Retained, runtime::ProtocolObject};
use objc2_foundation::{NSBundle, NSError, NSObject, NSObjectProtocol, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSettings, UNNotificationSound,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use tether_desktop_core::sync::lock;
use tether_plugin::Notification;
use tokio::sync::oneshot;

thread_local! {
    static DELEGATE: OnceCell<Retained<Delegate>> = const { OnceCell::new() };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "TetherDesktopNotificationDelegate"]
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
                if let Ok((_, plugin, Some(token))) =
                    serde_json::from_str::<(String, String, Option<String>)>(&identifier)
                {
                    super::push_command(super::Command::PluginNotification { plugin, token });
                }
            }
            finish.call(());
        }
    }
);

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
