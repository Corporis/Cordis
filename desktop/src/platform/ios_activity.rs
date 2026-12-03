//! User activities reaching an iPhone: a password manager's export
//! (Credential Exchange), and a terminal on a Mac offered through Handoff
//! (`handoff::ACTIVITY`). GPUI's scene delegate — the one UIKit hands
//! activities to — passes on only web links. So an activity is caught on
//! its way there: at launch, as GPUI reads the scene's connection options,
//! and later, as UIKit continues it on the running scene. Nothing else is
//! touched; GPUI still sees every activity it saw before.

use std::cell::RefCell;
use std::ffi::CStr;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{msg_send, sel};
use objc2_foundation::NSString;

/// The activity a credential export arrives as.
const EXCHANGE: &str = "ASCredentialExchangeActivity";

/// The most `userInfo` entries an offer is read from.
const MOST_FIELDS: usize = 16;

thread_local! {
    /// Exports caught and not yet handed to the Apple services.
    static CAUGHT: RefCell<Vec<Retained<AnyObject>>> = const { RefCell::new(Vec::new()) };
    /// Offers already handed to the window: UIKit's connection options may
    /// be read more than once, and one tap asks once.
    static OFFERED: RefCell<Vec<Retained<AnyObject>>> = const { RefCell::new(Vec::new()) };
    /// UIKit's and GPUI's own implementations, called after a look.
    static ORIGINAL: RefCell<[Option<Imp>; 2]> = const { RefCell::new([None, None]) };
}

/// Starts watching. Called before the scene connects, for a launch by an
/// export, and again once GPUI's scene delegate exists, for an export to
/// the running app; each watch is installed once.
pub fn catch() {
    type Launched = unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject;
    type Continued =
        unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject);
    // SAFETY: an implementation is called through its method's own signature.
    let (launched, continued) = unsafe {
        (
            std::mem::transmute::<Launched, Imp>(launched),
            std::mem::transmute::<Continued, Imp>(continued),
        )
    };
    replace(c"UISceneConnectionOptions", sel!(userActivities), 0, launched);
    replace(c"GPUIIosSceneDelegate", sel!(scene:continueUserActivity:), 1, continued);
}

/// The one-time tokens of the exports caught since last asked.
pub fn credential_tokens() -> Vec<String> {
    let caught = CAUGHT.with_borrow_mut(std::mem::take);
    caught.iter().filter_map(|activity| token(activity)).collect()
}

fn replace(class: &CStr, selector: Sel, slot: usize, with: Imp) {
    if ORIGINAL.with_borrow(|original| original[slot].is_some()) {
        return;
    }
    let Some(method) = AnyClass::get(class).and_then(|class| class.instance_method(selector))
    else {
        return;
    };
    // SAFETY: `with` has the method's own signature, and calls on to it.
    let original = unsafe { method.set_implementation(with) };
    ORIGINAL.with_borrow_mut(|slots| slots[slot] = Some(original));
}

fn original(slot: usize) -> Option<Imp> {
    ORIGINAL.with_borrow(|original| original[slot])
}

/// `-[UISceneConnectionOptions userActivities]`: what launched the app.
unsafe extern "C-unwind" fn launched(this: *mut AnyObject, selector: Sel) -> *mut AnyObject {
    let Some(imp) = original(0) else { return std::ptr::null_mut() };
    // SAFETY: UIKit's implementation, with its own signature.
    let set = unsafe {
        let imp: unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject =
            std::mem::transmute(imp);
        imp(this, selector)
    };
    if !set.is_null() {
        // SAFETY: an NSSet of NSUserActivity, alive for this call.
        let all: Retained<AnyObject> = unsafe { msg_send![set, allObjects] };
        let count: usize = unsafe { msg_send![&*all, count] };
        for index in 0..count {
            let activity: Retained<AnyObject> = unsafe { msg_send![&*all, objectAtIndex: index] };
            keep(activity);
        }
    }
    set
}

/// `-[GPUIIosSceneDelegate scene:continueUserActivity:]`: the running app.
unsafe extern "C-unwind" fn continued(
    this: *mut AnyObject,
    selector: Sel,
    scene: *mut AnyObject,
    activity: *mut AnyObject,
) {
    // SAFETY: UIKit hands a live activity for the call.
    if let Some(activity) = unsafe { Retained::retain(activity) } {
        keep(activity);
    }
    let Some(imp) = original(1) else { return };
    // SAFETY: GPUI's implementation, with its own signature.
    unsafe {
        let imp: unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject) =
            std::mem::transmute(imp);
        imp(this, selector, scene, activity);
    }
}

/// Keeps an export, and hands a Mac's terminal to the window; anything
/// else is GPUI's alone.
fn keep(activity: Retained<AnyObject>) {
    // SAFETY: every NSUserActivity answers its type.
    let kind: Retained<NSString> = unsafe { msg_send![&*activity, activityType] };
    let kind = kind.to_string();
    if kind == EXCHANGE {
        CAUGHT.with_borrow_mut(|caught| caught.push(activity));
    } else if kind == tether_desktop_core::handoff::ACTIVITY {
        let seen = OFFERED.with_borrow(|offered| {
            offered
                .iter()
                .any(|old| std::ptr::eq(Retained::as_ptr(old), Retained::as_ptr(&activity)))
        });
        if seen {
            return;
        }
        let info = strings(&activity);
        OFFERED.with_borrow_mut(|offered| offered.push(activity));
        super::push_command(super::Command::ContinueFrom(info));
    }
}

/// An activity's `userInfo`, its string entries only: what an offer is
/// written in. Anything else in it is left out, not guessed at.
fn strings(activity: &AnyObject) -> serde_json::Value {
    let mut fields = serde_json::Map::new();
    // SAFETY: an NSUserActivity's user info is an NSDictionary or nil, and
    // its keys an NSArray; each object is checked before it is read.
    unsafe {
        let info: Option<Retained<AnyObject>> = msg_send![activity, userInfo];
        let Some(info) = info else { return serde_json::Value::Object(fields) };
        let keys: Retained<AnyObject> = msg_send![&*info, allKeys];
        let count: usize = msg_send![&*keys, count];
        for index in 0..count.min(MOST_FIELDS) {
            let key: Retained<AnyObject> = msg_send![&*keys, objectAtIndex: index];
            let value: Option<Retained<AnyObject>> = msg_send![&*info, objectForKey: &*key];
            let (Some(key), Some(value)) = (
                key.downcast_ref::<NSString>(),
                value.as_deref().and_then(|v| v.downcast_ref::<NSString>()),
            ) else {
                continue;
            };
            fields.insert(key.to_string(), serde_json::Value::String(value.to_string()));
        }
    }
    serde_json::Value::Object(fields)
}

/// An export's token, under AuthenticationServices' own key: read once the
/// Apple services have loaded that framework.
fn token(activity: &AnyObject) -> Option<String> {
    // SAFETY: the framework's exported key, an immutable NSString.
    let key = unsafe {
        let symbol = libc::dlsym(libc::RTLD_DEFAULT, c"ASCredentialImportToken".as_ptr());
        let key = symbol.cast::<*const NSString>().as_ref()?;
        key.as_ref()?
    };
    // SAFETY: the activity's user info, and an NSUUID under the key.
    unsafe {
        let info: Option<Retained<AnyObject>> = msg_send![activity, userInfo];
        let uuid: Option<Retained<AnyObject>> = msg_send![&*info?, objectForKey: key];
        let string: Retained<NSString> = msg_send![&*uuid?, UUIDString];
        Some(string.to_string())
    }
}
