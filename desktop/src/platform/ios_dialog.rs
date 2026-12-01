//! A `Dialog` as a phone shows one (`DialogSurfacePhone`): the system's
//! alert over the window. The primary action is the preferred one, Cancel
//! is the cancel button, a destructive verb is drawn as one, and the
//! fields are the alert's own text fields.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{Message, msg_send, sel};
use objc2_foundation::{NSString, NSTimer};
use objc2_ui_kit::{
    UIAlertAction, UIAlertActionStyle, UIAlertController, UIAlertControllerStyle,
    UITextAutocapitalizationType, UITextAutocorrectionType, UITextContentTypeOneTimeCode,
    UITextContentTypePassword, UITextField, UIView, UIViewController,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tether_desktop_core::dialog::{Dialog, FieldKind, Reply, Role};

use tokio::sync::oneshot;

type Answer = Rc<RefCell<Option<oneshot::Sender<Option<Reply>>>>>;

/// Shows `dialog` over the window. The answer is the action and the
/// fields' values; `None` when it could not be shown.
pub fn ask(window: &gpui::Window, dialog: &Dialog) -> oneshot::Receiver<Option<Reply>> {
    let (sender, receiver) = oneshot::channel();
    let shown = MainThreadMarker::new().zip(presenter(window));
    let Some((marker, presenter)) = shown else {
        let _ = sender.send(None);
        return receiver;
    };
    let alert = UIAlertController::alertControllerWithTitle_message_preferredStyle(
        Some(&NSString::from_str(&dialog.title)),
        message(dialog).as_deref().map(NSString::from_str).as_deref(),
        UIAlertControllerStyle::Alert,
        marker,
    );
    for field in &dialog.fields {
        let field = field.clone();
        let configure = RcBlock::new(move |text: NonNull<UITextField>| {
            // SAFETY: UIKit hands the configuration block a live text field.
            let text = unsafe { text.as_ref() };
            configure_field(text, &field);
        });
        alert.addTextFieldWithConfigurationHandler(Some(&configure));
    }
    let answer: Answer = Rc::new(RefCell::new(Some(sender)));
    let mut cancel_taken = false;
    for index in dialog.button_order() {
        let action = &dialog.actions[index];
        // An alert has one cancel button; a second Cancel role is a plain one.
        let style = match action.role {
            Role::Cancel if !cancel_taken => {
                cancel_taken = true;
                UIAlertActionStyle::Cancel
            }
            Role::Destructive => UIAlertActionStyle::Destructive,
            _ => UIAlertActionStyle::Default,
        };
        let button = UIAlertAction::actionWithTitle_style_handler(
            Some(&NSString::from_str(&action.title)),
            style,
            Some(&pressed(&alert, &answer, index)),
            marker,
        );
        alert.addAction(&button);
        if dialog.default_action() == Some(index) {
            alert.setPreferredAction(Some(&button));
        }
    }
    present_when_settled(presenter, alert);
    receiver
}

thread_local! {
    /// Until when an alert waits: a page sliding in or out.
    static HELD_UNTIL: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Holds back alerts for `pending`.
pub fn hold(pending: Duration) {
    let until = (!pending.is_zero()).then(|| Instant::now() + pending);
    HELD_UNTIL.with(|held| held.set(until));
}

/// Presents `alert` on the next turn of the run loop — after whatever asked
/// for it has finished, a push it started included — and once any page
/// sliding in or out has come to rest.
fn present_when_settled(presenter: Retained<UIViewController>, alert: Retained<UIAlertController>) {
    let wait = HELD_UNTIL
        .with(|held| held.get())
        .map_or(Duration::ZERO, |until| until.saturating_duration_since(Instant::now()));
    let present = RcBlock::new(move |_: NonNull<NSTimer>| {
        presenter.presentViewController_animated_completion(&alert, true, None);
    });
    // SAFETY: a one-shot timer on the main run loop; the block runs there.
    let _ = unsafe {
        NSTimer::scheduledTimerWithTimeInterval_repeats_block(wait.as_secs_f64(), false, &present)
    };
}

/// Takes down an alert this window is showing, unanswered.
pub fn dismiss(window: &gpui::Window) {
    if let Some(root) = root(window)
        && root.presentedViewController().is_some()
    {
        root.dismissViewControllerAnimated_completion(true, None);
    }
}

/// The alert's message: what the dialog says, then its detail.
fn message(dialog: &Dialog) -> Option<String> {
    let parts: Vec<&str> =
        dialog.message.iter().chain(dialog.detail.iter()).map(String::as_str).collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

fn configure_field(text: &UITextField, field: &tether_desktop_core::dialog::Field) {
    text.setPlaceholder(Some(&NSString::from_str(&field.placeholder)));
    if !field.initial.is_empty() {
        text.setText(Some(&NSString::from_str(&field.initial)));
    }
    // An alert's field declares some text input traits and forwards the
    // rest to the input inside it; each is set where it is declared, and one
    // declared nowhere is left as it is. A host, a user, a code: nothing to
    // capitalise or correct; a password is hidden and offered to the
    // password manager.
    // SAFETY: each selector is a UITextInputTraits setter, sent only to an
    // object whose class declares it, with an argument of its type.
    unsafe {
        if let Some(to) = receiver(text, sel!(setAutocapitalizationType:)) {
            let _: () =
                msg_send![&*to, setAutocapitalizationType: UITextAutocapitalizationType::None];
        }
        if let Some(to) = receiver(text, sel!(setAutocorrectionType:)) {
            let _: () = msg_send![&*to, setAutocorrectionType: UITextAutocorrectionType::No];
        }
        if field.kind == FieldKind::Password
            && let Some(to) = receiver(text, sel!(setSecureTextEntry:))
        {
            let _: () = msg_send![&*to, setSecureTextEntry: true];
        }
        let content = match field.kind {
            FieldKind::Password => Some(UITextContentTypePassword),
            FieldKind::Code => Some(UITextContentTypeOneTimeCode),
            FieldKind::Text => None,
        };
        if let Some(content) = content
            && let Some(to) = receiver(text, sel!(setTextContentType:))
        {
            let _: () = msg_send![&*to, setTextContentType: content];
        }
    }
}

/// What declares `setter` for `text`: the field itself, or the object it
/// forwards that message to. `None` when neither does.
fn receiver(text: &UITextField, setter: Sel) -> Option<Retained<AnyObject>> {
    let object: &AnyObject = text.as_ref();
    if object.class().instance_method(setter).is_some() {
        return Some(object.retain());
    }
    // SAFETY: `forwardingTargetForSelector:` takes any selector and returns
    // the object the message would go to, or nil.
    let target: Option<Retained<AnyObject>> =
        unsafe { msg_send![text, forwardingTargetForSelector: setter] };
    target.filter(|target| target.class().instance_method(setter).is_some())
}

/// What a button does: answers once, with the fields as they stand.
fn pressed(
    alert: &Retained<UIAlertController>,
    answer: &Answer,
    index: usize,
) -> RcBlock<dyn Fn(NonNull<UIAlertAction>)> {
    let alert = alert.clone();
    let answer = answer.clone();
    RcBlock::new(move |_: NonNull<UIAlertAction>| {
        let values = alert
            .textFields()
            .map(|fields| {
                fields
                    .iter()
                    .map(|field| field.text().map(|text| text.to_string()).unwrap_or_default())
                    .collect()
            })
            .unwrap_or_default();
        if let Some(sender) = answer.borrow_mut().take() {
            let _ = sender.send(Some(Reply { action: index, values }));
        }
    })
}

/// The window's root view controller.
fn root(window: &gpui::Window) -> Option<Retained<UIViewController>> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::UiKit(uikit) = handle.as_raw() else { return None };
    // SAFETY: GPUI's handle names its live UIView on the main thread.
    let view: &UIView = unsafe { uikit.ui_view.cast::<UIView>().as_ref() };
    view.window()?.rootViewController()
}

/// What presents an alert: the controller on top of whatever is presented.
fn presenter(window: &gpui::Window) -> Option<Retained<UIViewController>> {
    let mut top = root(window)?;
    while let Some(next) = top.presentedViewController() {
        top = next;
    }
    Some(top)
}
