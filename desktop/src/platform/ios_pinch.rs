//! Two fingers pinched on the window: the text a step bigger or smaller,
//! as ⌘= and ⌘- make it on a Mac. GPUI recognises no pinch on a touch
//! screen, so UIKit's recognizer sits on its view, beside GPUI's own
//! touches rather than in their way; what it sees goes through the inbox.

use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_foundation::NSObject;
use objc2_ui_kit::{UIGestureRecognizer, UIGestureRecognizerState, UIPinchGestureRecognizer};

use super::{Command, pinch_step, push_command};

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this class
    // implements no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TetherPinchTarget"]
    struct PinchTarget;

    unsafe impl NSObjectProtocol for PinchTarget {}

    impl PinchTarget {
        #[unsafe(method(pinched:))]
        fn pinched(&self, recognizer: &UIPinchGestureRecognizer) {
            if recognizer.state() != UIGestureRecognizerState::Changed {
                return;
            }
            if let Some(step) = pinch_step(recognizer.scale()) {
                push_command(Command::TextStep(step));
                // Each step starts the next from where the fingers are.
                recognizer.setScale(1.0);
            }
        }
    }
);

thread_local! {
    static TARGET: std::cell::OnceCell<Retained<PinchTarget>> = const { std::cell::OnceCell::new() };
}

/// Puts the recognizer on the window's view, once.
pub fn install(window: &gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Some(main) = MainThreadMarker::new() else { return };
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::UiKit(uikit) = handle.as_raw() else { return };
    // SAFETY: GPUI's handle names its live UIView, and this is the main thread.
    let view: &objc2_ui_kit::UIView = unsafe { uikit.ui_view.cast().as_ref() };
    TARGET.with(|target| {
        if target.get().is_some() {
            return;
        }
        let made: Retained<PinchTarget> = unsafe { msg_send![PinchTarget::alloc(main), init] };
        let action: Sel = sel!(pinched:);
        // SAFETY: the target is kept for the life of the app, and its
        // `pinched:` takes the recognizer.
        let recognizer = unsafe {
            UIPinchGestureRecognizer::initWithTarget_action(
                UIPinchGestureRecognizer::alloc(main),
                Some(&made),
                Some(action),
            )
        };
        let recognizer: &UIGestureRecognizer = &recognizer;
        recognizer.setCancelsTouchesInView(false);
        recognizer.setDelaysTouchesBegan(false);
        view.addGestureRecognizer(recognizer);
        let _ = target.set(made);
    });
}
